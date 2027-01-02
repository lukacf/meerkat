#!/usr/bin/env node
// Fail-closed contract test for scripts/ci-cargo-lanes.mjs, the changed-path
// classifier behind the GitHub-hosted Cargo PR CI. Each fixture is a changed
// path list; the assertions pin the property the old `changed-paths`
// BuildBuddy mode violated: a build-relevant change always yields lanes.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { basename, dirname, join, relative, resolve } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { LANE_JOBS, acceptance, recordEvidence } from "./ci-product-evidence.mjs";
import {
  CI_ROW_STEPS,
  rowStepBindings,
  HOOK_SCRIPT,
  bindRowSteps,
  checkHookCoverage,
  excludedTestsFilter,
  hookModel,
  featureClosure,
  laneSelections,
  parseFilter,
  profileFilter,
  workspaceFeatures,
} from "./ci-hook-coverage.mjs";
import {
  CONNECT_CONSOLE_KNOWN_REDS,
  CONNECT_CONSOLE_TEST_DEBT,
  FEATURE_UNIT_SUITES,
  TOOLKIT_MOBKIT_KNOWN_REDS,
  TOOLKIT_MOBKIT_TEST_DEBT,
  checkKnownRedsDoc,
  featureSuiteFilters,
  featureSuiteFlags,
  GOVERNANCE_DOC_PATTERNS,
  GUARD_LANE_INPUTS,
  HOSTED_RUNNER_EXCLUDED_BINARIES,
  HOSTED_RUNNER_EXCLUDED_TESTS,
  LIVE_ROUNDTRIP,
  closureNoTests,
  MOB_CHAIN_CLIPPY_HEADS,
  MOB_CHAIN_INVALIDATED,
  PARTITIONED_UNIT_PACKAGES,
  pairConnectConsole,
  PR_UNIT_BUDGET_MINUTES,
  RELEASE_CANDIDATE_PATHS,
  ROW_DURATIONS,
  UNIT_ROWS_APART,
  UNIT_SOLO_PACKAGES,
  UNIT_SPLIT_PACKAGES,
  checkUnitRowsApart,
  checkUnitSplitPackages,
  unitPartList,
  WAVE_FIRST_SECONDS,
  WAVE_LANES,
  lockScope,
  nextestDefaultSelection,
  parseCargoLock,
  readRowDurations,
  rowKey,
  waveOf,
  compiledInDocKeys,
  readerEntryParts,
  readerLibraryParts,
  readerRows,
  rustLineCounts,
  touchesGuardLane,
  withTestFeatures,
} from "./ci-cargo-lanes.mjs";
import { readMetadata, workspacePackages } from "./rust-test-selector.mjs";
import { loadNonRustReaders } from "./ci-non-rust-readers.mjs";
import { CORE, loadProducts } from "./ci-products.mjs";
import { sections } from "./ci-selftest-sections.mjs";

const PRODUCTS = loadProducts();
// The lane selections the plan's rows must use: Core's (`--workspace` and an
// `--exclude` for every other product's package) and each product's (`-p`
// each of its packages).
const SELECTIONS = laneSelections(readMetadata(), { products: PRODUCTS });
// A test row selects with its lane selection's test flags: the selection
// plus every selected member's test features.
const selectionFlags = (product) => SELECTIONS.selections.get(product).testFlags;
const WORKSPACE_BY_NAME = new Map(workspacePackages(readMetadata()).map((pkg) => [pkg.name, pkg]));
// A package-scoped test row's flags with its members' test features.
const testRowFlags = (flags) => withTestFeatures(flags, WORKSPACE_BY_NAME);
import { durationsOf, rowOf } from "./ci-row-durations.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const classifier = resolve(here, "ci-cargo-lanes.mjs");
const root = resolve(here, "..");

// Each top-level block below is a section (scripts/ci-selftest-sections.mjs):
// this script starts worker processes of itself, and a block runs in the one
// worker that claims it. The blocks are independent: each plans its own
// fixtures and keeps what it writes in a directory of its own. The lines
// above ran in this process first, so the metadata and the lane selections'
// features are in the selectors' cache before the workers read them.
const section = await sections(import.meta.url);

function run(args, { input } = {}) {
  const result = spawnSync("node", [classifier, ...args], {
    cwd: root,
    encoding: "utf8",
    input,
    maxBuffer: 64 * 1024 * 1024,
  });
  return result;
}

function planFor(paths, extra = []) {
  const result = run(["--format", "json", ...extra, "--", ...paths]);
  assert.equal(result.status, 0, `classifier failed: ${result.stderr}`);
  return JSON.parse(result.stdout);
}

// A unit row's model cap: a partitioned lane's own (`budgetMinutes` in
// PARTITIONED_UNIT_PACKAGES), every other row's the packing cap.
const unitRowBudget = (plan, row) =>
  (row.partition !== undefined ? plan.pr_unit_lane_budget_minutes[row.packages[0]] : undefined) ?? plan.pr_unit_budget_minutes;

// A two-wave lane's rows from its GitHub outputs, both waves together: which
// wave a row starts in is the duration table's call.
function bothWaves(lines, first, rest) {
  return [...JSON.parse(lines[first]).include, ...JSON.parse(lines[rest]).include].filter((row) => row.name !== "none");
}

function assertLanes(plan, label) {
  assert.equal(plan.rust_changed, true, `${label}: rust_changed`);
  assert.ok(plan.shards.length >= 1, `${label}: at least one clippy/unit shard`);
  // Every changed package lints in a shard, or (a workspace-mode pull
  // request's chain heads) is named as linting on the push.
  const covered = new Set(plan.shards.flatMap((shard) => shard.packages));
  const pushClippy = new Set(plan.deferred_to_push?.clippy_packages ?? []);
  for (const name of plan.packages) {
    assert.ok(covered.has(name) !== pushClippy.has(name), `${label}: ${name} lints in exactly one of a shard and the push`);
  }
  for (const shard of plan.shards) {
    assert.match(shard.packages_flags ?? shard.package_flags, /^-p \S+( -p \S+)*$/, `${label}: shard flags`);
  }
  assert.ok(plan.closure.length >= plan.packages.length, `${label}: closure contains the packages`);
  for (const name of plan.packages) {
    assert.ok(plan.closure.includes(name), `${label}: closure includes ${name}`);
  }
  // Unit plan: every changed package is either in a unit shard (on a push,
  // one of the main unit lane's rows named in unit_rows_on_main) or named as
  // deferred to the push-to-main run, never dropped.
  const unitRows = unitRowsOf(plan, label);
  const unitCovered = unitLanesOf(unitRows.shards, label).flatMap((shard) => shard.packages);
  assert.deepEqual(
    [...unitCovered, ...plan.unit_deferred].sort(),
    [...plan.packages].sort(),
    `${label}: unit shards plus deferred packages partition the changed packages`,
  );
  for (const name of plan.unit_deferred) {
    assert.equal(plan.package_model[name].heavy_chain, true, `${label}: ${name} is deferred only because it compiles meerkat-mob`);
  }
  for (const shard of unitRows.shards) {
    const budget = unitRowBudget(plan, shard);
    assert.ok(
      shard.estimated_minutes <= budget,
      `${label}: pull-request unit lane ${shard.name} models ${shard.estimated_minutes} min, over the ${budget} min budget`,
    );
    assert.ok(
      shard.packages.length === 1 || shard.estimated_minutes <= plan.pr_unit_budget_minutes,
      `${label}: packed unit lane ${shard.name} models ${shard.estimated_minutes} min, over the ${plan.pr_unit_budget_minutes} min packing cap`,
    );
    for (const name of shard.packages) {
      assert.ok(!plan.package_model[name].heavy_chain, `${label}: ${name} must not run its unit tests in the pull request`);
    }
  }
  // No pull-request feature suite compiles meerkat-mob, and a pull request
  // runs only the suites it does not leave to the push.
  for (const suite of unitRows.suites) {
    assert.equal(plan.package_model[suite.packages[0]].heavy_chain, false, `${label}: ${suite.name} must not run in the pull request`);
    if (plan.event === "pull_request") assert.equal(suite.pull_request, true, `${label}: ${suite.name} runs on the push only`);
  }
  assertEventSplit(plan, label);
  // The push-to-main plan covers the whole workspace: the packed shards
  // plus the archived (build once, partitioned run) lanes, never both. A
  // package's default-feature archive is named after it (a feature suite's
  // adds `[id]`) and carries only its test features.
  const archivedPackages = plan.main_archive_builds
    .filter((build) => !build.name.includes("["))
    .map((build) => build.package_flags.match(/^-p (\S+)/)[1]);
  for (const build of plan.main_archive_builds.filter((candidate) => !candidate.name.includes("["))) {
    const name = build.package_flags.match(/^-p (\S+)/)[1];
    assert.equal(build.package_flags, testRowFlags(`-p ${name}`), `${label}: archive ${build.name} builds ${name} with its test features`);
  }
  const packed = unitLanesOf(plan.main_unit_shards, label).flatMap((shard) => shard.packages);
  for (const name of archivedPackages) {
    assert.ok(!packed.includes(name), `${label}: archived package ${name} is not also packed`);
  }
  assert.deepEqual(
    [...packed, ...archivedPackages].sort(),
    Object.keys(plan.package_model).sort(),
    `${label}: main unit shards and archived lanes cover every workspace package`,
  );
  assertArchivedLanes(plan, label);
  assertHookParity(plan, label);
}

// A plan's unit lanes from its unit rows: the rows of a partitioned lane
// (PARTITIONED_UNIT_PACKAGES) are one lane, the others a lane each. The rows
// of a partitioned lane are the same build, field for field, named
// "<lane> k of n" and running `--partition hash:k/n` for every k of 1..n,
// once each and in order, so together they run each of its tests once.
// A split package's part rows (UNIT_SPLIT_PACKAGES) as the one row they
// stand for. The parts of a row are named "<row> part k of n" for every k of
// 1..n, once each and in order; each is that row with the split feature and
// its own part feature added, so together they compile every unit-test
// module once; the first keeps the row's targets and the others run `--lib`
// alone, so the package's bin tests run once per row.
function unitPartLanes(rows, label) {
  const lanes = [];
  const groups = new Map();
  for (const row of rows) {
    if (row.unit_part === undefined) {
      lanes.push(row);
      continue;
    }
    const split = UNIT_SPLIT_PACKAGES.find((entry) => row.packages.includes(entry.package));
    assert.ok(split, `${label}: ${row.name} is a part of a package in UNIT_SPLIT_PACKAGES`);
    assert.deepEqual(row.packages, [split.package], `${label}: ${row.name} builds ${split.package} alone`);
    const suffix = ` part ${row.unit_part} of ${split.parts}`;
    assert.ok(row.name.endsWith(suffix), `${label}: ${row.name} is named after its part`);
    const added = [split.split, `${split.part}${row.unit_part}`];
    const tokens = row.package_flags.split(" ");
    const at = tokens.indexOf("--features");
    assert.ok(at >= 0, `${label}: ${row.name} passes features`);
    const features = tokens[at + 1].split(",");
    for (const feature of added) assert.equal(features.filter((name) => name === feature).length, 1, `${label}: ${row.name} passes ${feature} once`);
    assert.deepEqual(
      features.filter((name) => name === split.split || name.startsWith(split.part) || split.subsets?.includes(name)),
      added,
      `${label}: ${row.name} passes the split feature and its own part only`,
    );
    const rest = features.filter((name) => !added.includes(name));
    const lane = {
      ...row,
      name: row.name.slice(0, -suffix.length),
      package_flags: rest.length > 0 ? [...tokens.slice(0, at + 1), rest.join(","), ...tokens.slice(at + 2)].join(" ") : [...tokens.slice(0, at), ...tokens.slice(at + 2)].join(" "),
      ...(row.features ? { features: row.features.filter((name) => !added.includes(name)) } : {}),
    };
    delete lane.unit_part;
    // A part after the first runs the tests under its own modules only (the
    // first runs every test it compiles), on top of its row's own filter.
    if (row.unit_part > 1) {
      const own = `test(/^(${unitPartList(split).modules[String(row.unit_part)].join("|")})::/)`;
      const joined = /^\((.*)\) and \((.*)\)$/.exec(row.filter ?? "");
      if (joined && joined[2] === own) {
        lane.filter = joined[1];
      } else {
        assert.equal(row.filter, own, `${label}: ${row.name} runs the tests of its own modules`);
        delete lane.filter;
      }
    }
    if (!groups.has(lane.name)) {
      assert.equal(row.unit_part, 1, `${label}: ${lane.name} starts with its first part`);
      groups.set(lane.name, { lane, split, parts: [] });
      lanes.push(lane);
    } else if (row.targets !== undefined) {
      assert.equal(row.targets, "--lib", `${label}: ${row.name} runs the lib tests alone`);
      lane.targets = groups.get(lane.name).lane.targets;
    }
    const group = groups.get(lane.name);
    assert.deepEqual(lane, group.lane, `${label}: ${row.name} is its row with its part's features`);
    group.parts.push(row.unit_part);
  }
  for (const { lane, split, parts } of groups.values()) {
    assert.deepEqual(parts, Array.from({ length: split.parts }, (_, i) => i + 1), `${label}: ${lane.name} runs every part once`);
  }
  return lanes;
}

function unitLanesOf(allRows, label) {
  const rows = unitPartLanes(allRows, label);
  const lanes = [];
  const partitioned = new Map();
  for (const row of rows) {
    if (row.partition === undefined) {
      lanes.push(row);
      continue;
    }
    const match = row.partition.match(/^hash:([1-9][0-9]*)\/([1-9][0-9]*)$/);
    assert.ok(match, `${label}: ${row.name} runs a hash partition, not ${row.partition}`);
    const [, index, count] = match;
    const suffix = ` ${index} of ${count}`;
    assert.ok(row.name.endsWith(suffix), `${label}: ${row.name} is named after its partition ${row.partition}`);
    const lane = { ...row, name: row.name.slice(0, -suffix.length) };
    delete lane.partition;
    const key = JSON.stringify(lane);
    if (!partitioned.has(key)) {
      partitioned.set(key, { lane, count: Number(count), indices: [] });
      lanes.push(lane);
    }
    const group = partitioned.get(key);
    assert.equal(Number(count), group.count, `${label}: ${row.name} counts the partitions of its lane`);
    group.indices.push(Number(index));
  }
  for (const { lane, count, indices } of partitioned.values()) {
    assert.ok(count >= 2, `${label}: ${lane.name} has at least two partitions`);
    assert.deepEqual(indices, Array.from({ length: count }, (_, i) => i + 1), `${label}: ${lane.name} runs every partition once`);
  }
  return lanes;
}

// A plan's unit rows: the unit lane's in a pull request (or a release
// projection); on a push, which runs no unit lane, the main unit lane's rows
// that unit_rows_on_main names.
function unitRowsOf(plan, label) {
  if (plan.event === "pull_request" || plan.release_projection) {
    assert.deepEqual(plan.unit_rows_on_main, [], `${label}: only a push runs unit rows on main`);
    return { shards: plan.unit_shards, suites: plan.unit_feature_shards };
  }
  assert.deepEqual(plan.unit_shards, [], `${label}: a push runs no unit lane`);
  assert.deepEqual(plan.unit_feature_shards, [], `${label}: a push runs no unit feature rows`);
  const named = new Set(plan.unit_rows_on_main);
  const shards = plan.main_unit_shards.filter((row) => named.has(row.name));
  const suites = plan.main_feature_unit_shards.filter((row) => named.has(row.name));
  assert.equal(shards.length + suites.length, named.size, `${label}: every unit row on main is a main unit row`);
  return { shards, suites };
}

const unitOf = (plan) => unitRowsOf(plan, `${plan.event} plan`);

// A push runs no unit lane, and loses nothing by it: every row the unit lane
// would run for the same change (the pull request's unit shards, which the
// planner packs the same way for either event, and every feature suite of
// those packages, the ones a pull request leaves to the push included) is a
// row of the push's main unit lane, field for field: the same name, the same
// `-p` set (Cargo unifies features across the packages of one run), the same
// features and the same test-thread stack. assertUnitJobsMatch shows that
// the two jobs run a row with the same steps.
function assertUnitRowsOnMain(paths, label) {
  const push = planFor(paths, ["--event", "push"]);
  const pr = planFor(paths, ["--event", "pull_request"]);
  assert.deepEqual(push.unit_shards, [], `${label}: a push runs no unit lane`);
  assert.deepEqual(push.unit_feature_shards, [], `${label}: a push runs no unit feature rows`);
  const suiteNames = new Set([
    ...pr.unit_feature_shards.map((suite) => suite.name),
    ...(pr.deferred_to_push?.unit_feature_suites ?? []),
  ]);
  // A pull request's own suites, and the suites' definitions in its plan:
  // the rows the unit lane would run on a push.
  const expectedSuites = pr.main_feature_unit_shards.filter((suite) => suiteNames.has(suite.name));
  assert.equal(expectedSuites.length, suiteNames.size, `${label}: every unit suite is a defined feature suite`);
  for (const suite of pr.unit_feature_shards) {
    assert.deepEqual(expectedSuites.find((row) => row.name === suite.name), suite, `${label}: ${suite.name} is defined once`);
  }
  const expected = [...pr.unit_shards, ...expectedSuites];
  assert.deepEqual(push.unit_rows_on_main, expected.map((row) => row.name), `${label}: the push names the unit rows it runs on main`);
  const mainRows = [...push.main_unit_shards, ...push.main_feature_unit_shards];
  for (const row of expected) {
    assert.deepEqual(mainRows.filter((candidate) => candidate.name === row.name), [row], `${label}: unit row ${row.name} runs verbatim on main`);
  }
  // The rest of the workspace still runs on main, in rows of its own.
  const unitPackages = new Set(pr.unit_shards.flatMap((shard) => shard.packages));
  for (const shard of push.main_unit_shards.filter((row) => !push.unit_rows_on_main.includes(row.name))) {
    for (const name of shard.packages) assert.ok(!unitPackages.has(name), `${label}: ${name} runs once on main`);
  }
  return push;
}

// The unit and main-unit jobs run a row with the same steps. They differ
// only where a lane names itself: the job's name, condition, matrix and
// timeout, the test step's name and its empty-list error, and the log
// artifact's name. Every other line, the setup, the environment and the
// nextest command with its profile and flags included, is the same text.
const UNIT_JOB_LINES_THAT_DIFFER = [
  /^    name: (Main u|U)nit tests \(\$\{\{ matrix\.name \}\}\)$/,
  /^    if: \$\{\{ .* \}\}$/,
  /^      matrix: \$\{\{ fromJSON\(needs\.changes\.outputs\.(main_)?unit_shard_matrix\) \}\}$/,
  /^    timeout-minutes: \d+$/,
  /^      - name: Unit tests \((changed packages|workspace shard), lib and bin targets\)$/,
  /^          \[\[ -n "\$\{PACKAGES\}" \]\] \|\| \{ echo "::error::empty package list in a (main )?unit lane"; exit 1; \}$/,
  /^          name: sccache-log-(main-)?unit-\$\{\{ matrix\.name \}\}-\$\{\{ github\.run_id \}\}-\$\{\{ github\.run_attempt \}\}$/,
];
function jobLines(workflow, job) {
  const lines = workflow.split("\n");
  const start = lines.indexOf(`  ${job}:`);
  assert.ok(start >= 0, `ci.yml has a ${job} job`);
  let end = start + 1;
  while (end < lines.length && !/^ {0,2}\S/.test(lines[end])) end += 1;
  // Comments are not compared, shellcheck directives are: a copy keeps them.
  return lines
    .slice(start + 1, end)
    .filter((line) => line.trim() !== "" && (!line.trim().startsWith("#") || line.trim().startsWith("# shellcheck ")));
}
// The lines of one step of a job, after the line that names it.
function stepLines(workflow, job, name) {
  const lines = jobLines(workflow, job);
  const start = lines.indexOf(`      - name: ${name}`);
  assert.ok(start >= 0, `${job} has the step "${name}"`);
  let end = start + 1;
  while (end < lines.length && !lines[end].startsWith("      - name: ")) end += 1;
  return lines.slice(start + 1, end);
}
// The rule that gives a row of meerkat-meta its build-job count, in a step's
// lines: from the line that asks whether the row is one to the end of that
// block. Where the step has none, `start` is -1 and `lines` is empty.
function metaRowRule(step) {
  const start = step.indexOf('          if [[ "${META_ROW}" == "true" ]]; then');
  const end = start < 0 ? -1 : step.indexOf("          fi", start);
  return { start: end < 0 ? -1 : start, lines: end < 0 ? [] : step.slice(start, end + 1) };
}
const releasePrPrefix =
  "github.event_name == 'pull_request' && github.run_attempt == 1 && github.triggering_actor == 'meerkat-builder[bot]' && needs.changes.outputs.release_pr == 'true' && fromJSON('[\"self-hosted\",\"meerkat-gcp\"]') || ";
function assertUnitJobsMatch(workflow, label) {
  const unit = jobLines(workflow, "unit");
  const main = jobLines(workflow, "main-unit");
  assert.equal(unit.length, main.length, `${label}: the unit and main-unit jobs have the same lines`);
  unit.forEach((line, index) => {
    if (line === main[index]) return;
    if (line.startsWith("    runs-on: ${{ " + releasePrPrefix)) {
      assert.equal(line.replace(releasePrPrefix, ""), main[index], "unit has the same fallback as main-unit");
      return;
    }
    const allowed = UNIT_JOB_LINES_THAT_DIFFER.some((pattern) => pattern.test(line) && pattern.test(main[index]));
    assert.ok(allowed, `${label}: the unit and main-unit jobs differ in a line that is not a lane name: ${JSON.stringify(line)} / ${JSON.stringify(main[index])}`);
  });
  // One run of the row, and the known-red ratchet (a row with known reds
  // runs them alone after it, under their bounded profile).
  const nextest = unit.filter((line) => line.includes("nextest run"));
  const row = nextest.filter((line) => line.includes("--profile ci-pr "));
  assert.equal(row.length, 1, `${label}: one nextest run of the row in the unit job`);
  assert.ok(main.includes(row[0]), `${label}: main-unit runs the unit job's nextest command`);
  const ratchet = nextest.filter((line) => !row.includes(line));
  assert.equal(ratchet.length, 1, `${label}: the unit job's only other nextest run is the known-red ratchet`);
  assert.match(ratchet[0], /--profile ci-known-reds -E "\$\{KNOWN_REDS\}"/, `${label}: the ratchet runs the known reds alone`);
  assert.ok(main.includes(ratchet[0]), `${label}: main-unit runs the unit job's ratchet`);
}

// What each event runs. The push runs every lane over every target; a pull
// request (outside a release projection) leaves the closure-tests rows, the
// closure check, the feature checks, the governed JSONL and confinement
// lanes, the mob-chain integration suites, the `pullRequest: false` feature
// suites and the mob-chain test targets' Clippy to the push, and says so.
function assertEventSplit(plan, label) {
  const chain = (name) => plan.package_model[name]?.heavy_chain === true;
  if (plan.event === "push" || plan.release_projection) {
    if (plan.event === "push") assert.equal(plan.deferred_to_push, null, `${label}: a push defers nothing`);
    for (const shard of plan.shards) {
      assert.equal(shard.targets, "--all-targets", `${label}: ${shard.name} lints every target on the push`);
    }
    assert.equal(plan.closure_check, plan.rust_changed, `${label}: the push checks the closure on a Rust change`);
    assert.equal(plan.rustdoc, plan.rust_changed, `${label}: the push runs the workspace rustdoc on a Rust change`);
    assert.equal(plan.governed_jsonl, plan.rust_changed, `${label}: the push runs governed JSONL on a Rust change`);
    assert.equal(plan.mcp_confinement_positive, plan.rust_changed, `${label}: the push runs the confinement lane on a Rust change`);
    // Every Rust change is an ordinary reason: the CI gate keeps such a lane
    // in a pull request's budget (a push enforces none).
    assert.deepEqual(
      plan.guard_lane_reasons,
      plan.rust_changed ? { governed_jsonl: ["every_rust_change"], mcp_confinement_positive: ["every_rust_change"] } : {},
      `${label}: the push's guard lane reasons`,
    );
    return;
  }
  assert.equal(plan.event, "pull_request", `${label}: event`);
  const deferred = plan.deferred_to_push;
  assert.ok(deferred, `${label}: a pull request names what it leaves to the push`);
  assert.deepEqual(plan.closure_test_rows, [], `${label}: no closure-tests row in a pull request`);
  assert.deepEqual(plan.feature_check_jobs, [], `${label}: no feature-combination job in a pull request`);
  assert.equal(plan.closure_check, false, `${label}: no closure check in a pull request`);
  assert.equal(plan.rustdoc, false, `${label}: no workspace rustdoc in a pull request`);
  // An exact-profile lane runs in a pull request exactly when it touches
  // that lane's own inputs or changes its definition; otherwise the push
  // runs it.
  for (const lane of ["governed_jsonl", "mcp_confinement_positive"]) {
    const runs =
      plan.rust_changed && (touchesGuardLane(lane, plan.changed_paths) || plan.guard_definitions_changed.includes(lane));
    assert.equal(plan[lane], runs, `${label}: ${lane} runs in a pull request only on its own inputs or definition`);
    assert.equal(deferred[lane], plan.rust_changed && !runs, `${label}: ${lane} deferral`);
    // The reason the plan exports for the CI gate's budget is the one that
    // planned the lane; an unknown diff is the only other one.
    const reasons = plan.guard_lane_reasons[lane];
    assert.equal(reasons !== undefined, plan[lane], `${label}: ${lane} has a reason exactly when it runs`);
    if (reasons && reasons.join() !== "diff_unknown") {
      assert.deepEqual(
        reasons,
        [
          ...(plan.guard_definitions_changed.includes(lane) ? ["definition_changed"] : []),
          ...(touchesGuardLane(lane, plan.changed_paths) ? ["inputs_changed"] : []),
        ],
        `${label}: ${lane}'s reasons`,
      );
    }
  }
  assert.equal(deferred.closure_check, plan.rust_changed);
  assert.equal(deferred.rustdoc, plan.rust_changed);
  for (const suite of plan.integration_suites) {
    assert.equal(chain(suite.packages[0]), false, `${label}: integration suite ${suite.name} compiles meerkat-mob`);
  }
  for (const shard of plan.shards) {
    const kinds = new Set(shard.packages.map(chain));
    assert.equal(kinds.size, 1, `${label}: ${shard.name} mixes mob-chain packages with others`);
    if (kinds.has(true)) {
      assert.ok(["--lib", "--bins", "--lib --bins"].includes(shard.targets), `${label}: ${shard.name} lints ${shard.targets}`);
    } else {
      assert.equal(shard.targets, "--all-targets", `${label}: ${shard.name} lints every target`);
    }
  }
  // The chain heads' whole Clippy waits for the push only when the change
  // invalidates meerkat-mob's build (always in workspace mode), and says so.
  // A product's mob-chain packages are chain heads of their own.
  const heads = plan.packages.filter(
    (name) => MOB_CHAIN_CLIPPY_HEADS.includes(name) || (plan.package_model[name].product !== CORE && chain(name)),
  );
  if (plan.mode === "workspace") {
    assert.deepEqual(deferred.clippy_packages, heads, `${label}: a workspace pull request leaves the chain heads' Clippy to the push`);
  }
  assert.ok(deferred.clippy_packages.every((name) => heads.includes(name)), `${label}: only chain heads lint on the push alone`);
  assert.equal(
    deferred.clippy_packages_reason,
    deferred.clippy_packages.length > 0 ? MOB_CHAIN_INVALIDATED : "",
    `${label}: the deferral names its reason`,
  );
  assert.deepEqual(
    deferred.clippy_test_targets,
    plan.packages.filter((name) => chain(name) && !deferred.clippy_packages.includes(name)),
    `${label}: the chain's test targets lint on the push`,
  );
}

const HOOK_STACK = 8 * 1024 * 1024;
// The rows' stack is the one the hook exports for its lanes.
if (section()) {
  const hook = readFileSync(resolve(root, "scripts/pre-push-unit.sh"), "utf8");
  const exported = [...hook.matchAll(/^export RUST_MIN_STACK="\$\{RUST_MIN_STACK:-(\d+)\}"$/gm)];
  assert.equal(exported.length, 1, "scripts/pre-push-unit.sh exports one default RUST_MIN_STACK");
  assert.equal(Number(exported[0][1]), HOOK_STACK, "the hook's lanes run on the closure rows' stack");
}

// The hooks whose lanes CI runs before merge stay manual-only: no push runs
// the deterministic gate (cargo-test, scripts/pre-push-unit.sh, whose lanes
// the closure-tests rows run) or the machine codegen and TLC lanes
// (machine-codegen-drift and machine-codegen-verify; the ratchets and
// tlc-audits jobs). The hook config is read without a YAML package: a hook
// starts at `      - id: NAME`, its keys are indented eight spaces and its
// stages are a flow list; anything else is refused rather than guessed.
const MANUAL_ONLY_HOOKS = ["cargo-test", "machine-codegen-drift", "machine-codegen-verify"];
function automaticManualOnlyHooks(config) {
  const defaults = config.match(/^default_stages: \[([^\]]*)\]$/m);
  assert.ok(defaults, ".pre-commit-config.yaml gives default_stages as a flow list");
  const listed = (value) => value.split(",").map((item) => item.trim()).filter(Boolean);
  const stages = new Map();
  for (const block of config.split(/^      - id: /m).slice(1)) {
    const id = block.slice(0, block.indexOf("\n")).trim();
    assert.ok(!stages.has(id), `${id} is defined once`);
    const keys = [...block.matchAll(/^        stages:(.*)$/gm)];
    assert.ok(keys.length <= 1, `${id} names its stages once`);
    if (keys.length === 0) {
      stages.set(id, listed(defaults[1]));
      continue;
    }
    const flow = keys[0][1].match(/^ \[([^\]]*)\]$/);
    assert.ok(flow, `${id}: stages is a flow list`);
    stages.set(id, listed(flow[1]));
  }
  for (const id of MANUAL_ONLY_HOOKS) assert.ok(stages.has(id), `.pre-commit-config.yaml defines ${id}`);
  return MANUAL_ONLY_HOOKS.filter((id) => JSON.stringify(stages.get(id)) !== JSON.stringify(["manual"]));
}
if (section()) {
  const config = readFileSync(resolve(root, ".pre-commit-config.yaml"), "utf8");
  assert.deepEqual(automaticManualOnlyHooks(config), [], "cargo-test and the machine codegen hooks stay manual-only");
  // Nor does any hook run Clippy: the required CI Clippy lanes lint every
  // package before merge.
  assert.ok(!/pre-push-clippy|id: cargo-clippy/.test(config), "no hook runs the Clippy body");
  assert.ok(!existsSync(resolve(root, "scripts/pre-push-clippy.sh")), "scripts/pre-push-clippy.sh stays deleted");
  // Each made automatic, on a push stage or on the default stages, fails.
  const manual = "        stages: [manual]\n";
  for (const id of MANUAL_ONLY_HOOKS) {
    const start = config.indexOf(`\n      - id: ${id}\n`);
    const next = config.indexOf("\n      - id: ", start + 1);
    const at = config.indexOf(manual, start);
    assert.ok(start >= 0 && at > start && (next < 0 || at < next), `${id} declares ${manual.trim()}`);
    const pushed = `${config.slice(0, at)}        stages: [pre-push]\n${config.slice(at + manual.length)}`;
    assert.deepEqual(automaticManualOnlyHooks(pushed), [id], `${id} on the push stage fails the check`);
    const defaulted = config.slice(0, at) + config.slice(at + manual.length);
    assert.deepEqual(automaticManualOnlyHooks(defaulted), [id], `${id} on the default stages fails the check`);
  }
}
const OTHER_E2E_LANES = ["e2e_auth_lane", "e2e_build_lane", "e2e_system_lane", "e2e_live_lane", "e2e_smoke_lane", "e2e_models_lane"];

// The closure-tests rows: the deterministic workspace lanes' coverage
// (scripts/pre-push-unit.sh) for the test scope (the reverse-dependency
// closure plus the readers of changed non-Rust inputs), each row naming
// exactly the binaries it runs. The lib row exists only on a named runner;
// without one the plan leaves the kind(lib) lane to the unit lanes.
function assertHookParity(plan, label) {
  assert.deepEqual(
    plan.test_scope,
    [...new Set([...plan.closure, ...plan.reader_packages])].sort(),
    `${label}: the test scope is the closure plus the non-Rust readers`,
  );
  assert.deepEqual(plan.hook_coverage.missing, [], `${label}: every hook binary in scope has a row`);
  assert.deepEqual(plan.hook_coverage.errors, [], `${label}: every row builds`);
  if (plan.deferred_to_push) {
    // A pull request runs no row; its push runs them, and the coverage
    // above was checked against those rows.
    assert.deepEqual(plan.closure_test_rows, [], `${label}: a pull request runs no closure-tests row`);
    assert.equal(plan.deferred_to_push.closure_test_rows > 0, plan.test_scope.length > 0, `${label}: the push runs the rows`);
    return;
  }
  const libRows = plan.closure_test_rows.filter((row) => row.lane === "lib");
  if (plan.lib_row_runner === null) {
    assert.deepEqual(libRows, [], `${label}: no lib row without a runner for it`);
    assert.deepEqual(plan.hook_retained_lanes, ["workspace unit lane"], `${label}: the unit lanes keep the kind(lib) lane`);
  } else {
    assert.deepEqual(plan.hook_retained_lanes, [], `${label}: a plan with a lib row leaves no lane without a row`);
    assert.equal(plan.hook_coverage.hook_retained, 0, `${label}: and no binary`);
    for (const row of libRows) assert.equal(row.runner, plan.lib_row_runner, `${label}: the lib row runs on its runner`);
  }
  for (const row of plan.closure_test_rows.filter((candidate) => candidate.lane !== "lib")) {
    assert.equal(row.runner, undefined, `${label}: ${row.name} runs on its job's runner`);
  }
  const names = plan.closure_test_rows.map((row) => row.name);
  assert.equal(new Set(names).size, names.length, `${label}: closure test row names are unique`);
  const runs = [];
  for (const row of plan.closure_test_rows) {
    assert.ok(row.binaries.length > 0, `${label}: ${row.name} names its binaries`);
    assert.ok(["ci-unit", "ci-integration"].includes(row.profile), `${label}: ${row.name} profile ${row.profile}`);
    assert.equal(row.no_tests, closureNoTests(row.binaries), `${label}: ${row.name} no-tests policy`);
    // Core's rows run on the hook's stack; a product's on its own test
    // stack (ci/products.json test_stack) when it sets one.
    const productStack = PRODUCTS.find((product) => product.name === row.product && product.name !== CORE)?.testStack;
    assert.equal(row.rust_min_stack, productStack ?? HOOK_STACK, `${label}: ${row.name} runs on its product's test stack`);
    for (const feature of row.package_flags.match(/--features (\S+)/)?.[1]?.split(",") ?? []) {
      assert.match(feature, /^[A-Za-z0-9_-]+\/[A-Za-z0-9_-]+$/, `${label}: ${row.name} names each feature's package`);
    }
    // Every Core row but HeadCanonical selects Core's whole workspace (the
    // hook's own selection), so Cargo resolves features exactly as the
    // hook's build does; a product's row selects exactly that product's
    // packages. No row selects the bare workspace (it would mix products).
    assert.notEqual(row.package_flags.trim(), "--workspace", `${label}: ${row.name} mixes the products`);
    if (row.lane !== "headcanonical") {
      assert.equal(row.package_flags, selectionFlags(row.product), `${label}: ${row.name} selects its product's lane selection`);
    }
    if (row.lane === "lib") {
      assert.equal(row.test_flags, "--lib", `${label}: ${row.name} runs lib tests`);
      // --workspace --lib also builds proc-macro crates' tests, which the
      // hook's kind(lib) lane does not run and the row does not name.
      assert.match(row.filter, /^kind\(lib\)( & \(.+\))?$/, `${label}: ${row.name} runs only kind(lib) binaries`);
      assert.deepEqual(row.binaries, row.packages, `${label}: ${row.name} lists one lib binary per package`);
    } else {
      // Every named target is one of the row's binaries, and the reverse (a
      // name shared by several members names all of their binaries).
      const named = [...new Set([...row.test_flags.matchAll(/--test (\S+)/g)].map((match) => match[1]))].sort();
      assert.deepEqual(named, [...new Set(row.binaries.map((binary) => binary.split("::")[1]))].sort(), `${label}: ${row.name} names exactly its binaries`);
      for (const binary of row.binaries) {
        assert.ok(row.packages.includes(binary.split("::")[0]), `${label}: ${row.name} selects the package of ${binary}`);
      }
    }
    // The partitions of one selection run its binaries once between them
    // (the coverage check requires every partition): count the group once.
    if (row.partition !== undefined) {
      assert.match(row.partition, /^count:[1-9][0-9]*\/[1-9][0-9]*$/, `${label}: ${row.name} runs a count partition`);
    }
    if (row.lane !== "headcanonical" && (row.partition === undefined || row.partition.startsWith("count:1/"))) {
      runs.push(...row.binaries);
    }
  }
  assert.equal(new Set(runs).size, runs.length, `${label}: each hook binary runs in one row (HeadCanonical's own build aside)`);
  for (const lane of OTHER_E2E_LANES) {
    assert.ok(!runs.includes(`meerkat-integration-tests::${lane}`), `${label}: ${lane} is outside the hook's fast selection`);
  }
  assert.equal(
    plan.closure_test_rows.some((row) => row.lane === "headcanonical"),
    plan.test_scope.includes("meerkat-mob"),
    `${label}: HeadCanonical runs exactly when meerkat-mob is in scope`,
  );
  assert.equal(
    plan.closure_test_rows.some((row) => row.lane === "e2e-fast"),
    plan.test_scope.includes("meerkat-integration-tests"),
    `${label}: e2e-fast runs exactly when meerkat-integration-tests is in scope`,
  );
}

// Every archive build is executed by exactly its partitions, 1..n of n, and
// names unique archives (they name matrix rows and artifacts).
function assertArchivedLanes(plan, label) {
  const archives = plan.main_archive_builds.map((build) => build.archive);
  assert.equal(new Set(archives).size, archives.length, `${label}: archive names are unique`);
  for (const build of plan.main_archive_builds) {
    assert.match(build.archive, /^[A-Za-z0-9_-]+$/, `${label}: archive ${build.archive} is artifact-safe`);
    assert.ok(build.partitions >= 2, `${label}: ${build.name} fans out`);
    const partitions = plan.main_archive_runs
      .filter((run) => run.archive === build.archive)
      .map((run) => run.partition);
    assert.deepEqual(
      partitions,
      Array.from({ length: build.partitions }, (_, index) => `hash:${index + 1}/${build.partitions}`),
      `${label}: ${build.name} runs every partition exactly once`,
    );
  }
  assert.equal(
    plan.main_archive_runs.length,
    plan.main_archive_builds.reduce((sum, build) => sum + build.partitions, 0),
    `${label}: no partition run without its archive build`,
  );
}

// Core touch: the direct lanes are meerkat-core's; the closure is nearly the
// whole workspace (everything depends on core).
if (section()) {
  const plan = planFor(["crates/meerkat-core/src/lib.rs"]);
  assert.equal(plan.mode, "packages");
  assert.deepEqual(plan.packages, ["meerkat-core"]);
  assertLanes(plan, "core touch");
  assert.ok(plan.closure.length >= 40, `core closure spans the workspace (${plan.closure.length})`);
  assert.ok(plan.closure.includes("meerkat-mob"), "core closure includes meerkat-mob");
  assert.ok(plan.closure.includes("rkat"), "core closure includes rkat");
  assert.equal(plan.shards.length, 1);
  assert.deepEqual(plan.unit_shards, [], "a push runs no unit lane");
  assert.deepEqual(plan.unit_rows_on_main, ["core"], "the push runs core's unit row on main");
  assert.deepEqual(plan.unit_deferred, []);
  assert.equal(plan.wasm, true, "core is in the wasm runtime closure: the push runs the wasm lanes");
  assert.equal(plan.machine_authority, false);
  // Core is a crate the wasm build compiles, so a pull request runs
  // wasm-check too; the example web suites only for their own inputs.
  const pr = planFor(["crates/meerkat-core/src/lib.rs"], ["--event", "pull_request"]);
  assert.equal(pr.wasm, true, "a pull request runs wasm-check for a crate the web runtime compiles");
  assert.equal(pr.example_web, false, "but not the example web suites");
  assert.deepEqual(pr.unit_shards.map((shard) => shard.packages), [["meerkat-core"]], "core runs its unit tests in the pull request");
  assertLanes(pr, "core touch (pull request)");
}

// The meerkat-mob compile chain: a mob touch gets its clippy lane in the pull
// request and no pull-request unit lane; its unit tests are named as
// deferred to the push-to-main run. The chain is computed from metadata.
if (section()) {
  const plan = planFor(["crates/meerkat-mob/src/lib.rs"]);
  assert.equal(plan.mode, "packages");
  assert.deepEqual(plan.packages, ["meerkat-mob"]);
  assert.equal(plan.shards.length, 1, "clippy lane for mob");
  assert.deepEqual(plan.unit_shards, [], "no pull-request unit lane may compile meerkat-mob");
  assert.deepEqual(plan.unit_deferred, ["meerkat-mob"]);
  assert.ok(plan.package_model["meerkat-mob"].estimated_minutes > plan.pr_unit_budget_minutes, "mob's own lane models over budget");
  assertLanes(plan, "mob touch");
  for (const name of ["meerkat-mob", "meerkat-rpc", "meerkat-rest", "rkat", "meerkat-mob-mcp", "meerkat-integration-tests", "meerkat-web-runtime", "meerkat-machine-codegen"]) {
    assert.ok(plan.unit_deferred_chain.includes(name), `${name} compiles meerkat-mob in its unit lane and is in the deferred chain`);
  }
  // xtask reaches meerkat-mob only through meerkat-machine-codegen's
  // dev-dependency, which Cargo never builds for xtask: not in the chain.
  for (const name of ["meerkat-core", "meerkat-runtime", "meerkat-session", "meerkat", "xtask", "machine-dsl-tests"]) {
    assert.ok(!plan.unit_deferred_chain.includes(name), `${name} does not compile meerkat-mob in its unit lane`);
  }
}
if (section()) {
  // A session change runs session's unit lane; rkat stays deferred.
  const plan = planFor(["crates/meerkat-cli/src/main.rs", "crates/meerkat-session/src/lib.rs"]);
  assert.deepEqual(plan.unit_deferred, ["rkat"]);
  assert.deepEqual(unitOf(plan).shards.map((shard) => shard.packages).sort(), [["meerkat-session"]]);
  assertLanes(plan, "cli + session");
}

// Runtime's ordinary unit tests remain in the pull request even when its
// authorization dependency has native facade fixtures in its own dev graph.
// The lane runs as the rows of its hash partitions (below), under a model
// cap of its own; the packing cap of the other rows stays where it was.
if (section()) {
  const plan = planFor(["crates/meerkat-runtime/src/lib.rs"]);
  assert.equal(plan.pr_unit_budget_minutes, 21, "the packing cap of the pull-request unit rows stays 21");
  assert.deepEqual(plan.pr_unit_lane_budget_minutes, { "meerkat-runtime": 24 }, "runtime's partitioned lane has the one cap of its own");
  for (const lane of PARTITIONED_UNIT_PACKAGES) {
    assert.ok(
      lane.budgetMinutes === undefined || lane.budgetMinutes > PR_UNIT_BUDGET_MINUTES,
      `${lane.package}: a lane's own cap is above the packing cap`,
    );
  }
  assert.deepEqual(
    unitLanesOf(unitOf(plan).shards, "runtime touch").map((shard) => shard.packages).sort(),
    [["meerkat-runtime"]],
    "runtime retains its pull-request unit lane",
  );
  assert.deepEqual(plan.unit_deferred, [], "runtime unit tests are not deferred");
  assert.ok(!plan.unit_deferred_chain.includes("meerkat-runtime"), "runtime remains outside the mob build chain");
  const runtimeRows = unitOf(plan).shards.filter((shard) => shard.packages.includes("meerkat-runtime"));
  assert.equal(runtimeRows.length, 2, "runtime retains both hash partitions");
  const runtime = plan.package_model["meerkat-runtime"];
  const pkg = WORKSPACE_BY_NAME.get("meerkat-runtime");
  const tests = join(dirname(pkg.manifest_path), "tests", "/");
  const roots = new Set(pkg.targets.filter((target) => target.kind.includes("test")).map((target) => target.src_path));
  let integrationLines = 0;
  for (const file of roots) {
    if (file.startsWith(tests) && !pkg.targets.some((target) => target.src_path === file && !target.kind.includes("test"))) {
      integrationLines += readFileSync(file, "utf8").split("\n").length;
    }
  }
  assert.ok(integrationLines > 0, "the runtime has independent integration binaries");
  assert.equal(runtime.unit_lines, runtime.lines - integrationLines, "exclude only the integration target roots");
  const cost = runtime.unit_lines + 8000 * runtime.dependency_closure;
  assert.equal(runtime.unit_estimated_minutes, Math.round((1 + cost / 35000) * 10) / 10);
  for (const row of runtimeRows) {
    assert.equal(row.estimated_cost, cost, "each partition builds the entire unit target with its dependencies");
    assert.equal(row.estimated_minutes, runtime.unit_estimated_minutes);
    assert.equal(unitRowBudget(plan, row), 24, `${row.name}: a partition row has the lane's own cap`);
    assert.ok(row.estimated_minutes <= 24, `${row.name}: runtime's unit lane fits its cap`);
  }
}

// A partitioned unit lane (PARTITIONED_UNIT_PACKAGES): a pull request runs
// the package's lane as one row per hash partition, each the build of the
// package alone; a push runs the same rows verbatim in the main unit lane;
// the matrices carry each of those rows' partition, and no other row's; and
// the three unit jobs pass it to nextest. A row name holds no character an
// artifact name refuses: the jobs name each row's sccache log after it.
if (section()) {
  const ARTIFACT_NAME_REFUSES = /[":<>|*?\r\n\\/]/;
  const githubLines = (args) =>
    Object.fromEntries(run(["--format", "github", ...args]).stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  const metadataPackages = workspacePackages(readMetadata());
  assert.ok(PARTITIONED_UNIT_PACKAGES.length > 0, "a package runs a partitioned unit lane");
  for (const { package: pkg, partitions } of PARTITIONED_UNIT_PACKAGES) {
    const lib = metadataPackages.find((one) => one.name === pkg)?.targets.find((target) => target.kind.includes("lib"));
    assert.ok(lib, `${pkg} is a workspace package with a library`);
    const path = relative(root, lib.src_path);
    const expected = Array.from({ length: partitions }, (_, index) => `hash:${index + 1}/${partitions}`);
    const pr = planFor([path], ["--event", "pull_request"]);
    assertLanes(pr, `${pkg} touch (pull request)`);
    const rows = pr.unit_shards.filter((row) => row.packages.includes(pkg));
    assert.deepEqual(rows.map((row) => row.partition), expected, `${pkg}: one pull-request unit row per partition`);
    for (const row of rows) {
      assert.deepEqual(row.packages, [pkg], `${row.name}: the partitioned lane builds ${pkg} alone`);
      assert.doesNotMatch(row.name, ARTIFACT_NAME_REFUSES, `${row.name}: the row name is an artifact name`);
    }
    const push = assertUnitRowsOnMain([path], `${pkg} touch`);
    assertLanes(push, `${pkg} touch (push)`);
    const prMatrix = JSON.parse(githubLines(["--event", "pull_request", "--", path]).unit_shard_matrix).include;
    const pushLines = githubLines(["--event", "push", "--", path]);
    const pushMatrix = bothWaves(pushLines, "main_unit_shard_matrix", "main_unit_rest_shard_matrix");
    for (const [label, matrix] of [["pull request", prMatrix], ["push", pushMatrix]]) {
      assert.deepEqual(
        matrix.filter((row) => row.partition !== undefined).map((row) => [row.name, row.packages, row.partition]),
        rows.map((row) => [row.name, row.package_flags, row.partition]),
        `${pkg} (${label}): the matrix carries the partitioned rows' partitions, and only theirs`,
      );
    }
  }
  const workflow = readFileSync(resolve(root, ".github/workflows/ci.yml"), "utf8");
  for (const job of ["unit", "main-unit", "main-unit-rest"]) {
    const text = jobLines(workflow, job).join("\n");
    assert.match(text, /^ {10}PARTITION: \$\{\{ matrix\.partition \}\}$/m, `${job} reads the row's partition`);
    assert.match(
      text,
      /^ {10}if \[\[ -n "\$\{PARTITION\}" \]\]; then\n {12}partition_args=\(--partition "\$\{PARTITION\}"\)\n {10}fi$/m,
      `${job} passes a partition only for a row that sets one`,
    );
    assert.match(
      text,
      /nextest run \$\{PACKAGES\} \$\{TARGETS\} --profile ci-pr "\$\{partition_args\[@\]\}" "\$\{filter_args\[@\]\}" \\$/m,
      `${job} runs the row's partition and filter`,
    );
  }
}

// A feature suite built with other packages, or with known reds: the
// toolkit-mobkit[native-host] suite builds toolkit-mobkit with meerkat-connect
// (which turns its native host on), runs toolkit-mobkit's tests only and
// none of its known reds, then runs the known reds that fail every time and
// needs each one to fail. Its known-red list and the crate's test-debt page
// name the same tests under the same classes.
if (section()) {
  const suite = FEATURE_UNIT_SUITES.find((candidate) => candidate.package === "toolkit-mobkit" && candidate.id === "native-host");
  assert.ok(suite, "toolkit-mobkit has a native-host feature suite");
  assert.deepEqual(suite.with, ["meerkat-connect"], "the native-host suite builds with meerkat-connect");
  assert.equal(suite.pullRequest, false, "the native-host suite runs on the push only");
  assert.equal(featureSuiteFlags(suite), "-p toolkit-mobkit -p meerkat-connect --features toolkit-mobkit/native-host");
  const steady = TOOLKIT_MOBKIT_KNOWN_REDS.filter((entry) => !entry.intermittent);
  const filters = featureSuiteFilters(suite);
  assert.ok(filters.filter.startsWith("package(toolkit-mobkit) and not (test(="), "the suite runs its package's tests, without its known reds");
  for (const entry of TOOLKIT_MOBKIT_KNOWN_REDS) {
    assert.ok(filters.filter.includes(`test(=${entry.test})`), `the suite excludes ${entry.test}`);
    assert.equal(filters.known_reds.includes(`test(=${entry.test})`), !entry.intermittent, `the ratchet runs ${entry.test} unless it is intermittent`);
  }
  assert.ok(filters.known_reds.startsWith("package(toolkit-mobkit) and (test(="), "the ratchet runs the package's steady known reds");
  assert.equal(filters.known_red_count, steady.length, "the ratchet counts the steady known reds");
  // A suite without companions or known reds keeps its plain flags and no filter.
  const plain = FEATURE_UNIT_SUITES.find((candidate) => candidate.package === "meerkat-live" && candidate.id === "webrtc");
  assert.equal(featureSuiteFlags(plain), "-p meerkat-live --features webrtc");
  assert.deepEqual(featureSuiteFilters(plain), {});
  // A suite whose known reds are all intermittent excludes them and runs no
  // ratchet: meerkat-connect's console suite.
  const intermittentOnly = FEATURE_UNIT_SUITES.find((candidate) => candidate.package === "meerkat-connect" && candidate.id === "console");
  assert.equal(featureSuiteFlags(intermittentOnly), "-p meerkat-connect --features console");
  assert.ok(
    CONNECT_CONSOLE_KNOWN_REDS.length > 0 && CONNECT_CONSOLE_KNOWN_REDS.every((entry) => entry.intermittent),
    "the console suite's known reds are intermittent",
  );
  const consoleFilters = featureSuiteFilters(intermittentOnly);
  assert.ok(consoleFilters.filter.startsWith("not (test(="), "the console suite runs without its intermittent known reds");
  for (const entry of CONNECT_CONSOLE_KNOWN_REDS) {
    assert.ok(consoleFilters.filter.includes(`test(=${entry.test})`), `the console suite excludes ${entry.test}`);
  }
  assert.equal(consoleFilters.known_reds, undefined, "intermittent known reds get no ratchet");
  assert.equal(consoleFilters.known_red_count, undefined, "intermittent known reds get no ratchet count");
  checkKnownRedsDoc(readFileSync(resolve(root, CONNECT_CONSOLE_TEST_DEBT), "utf8"), CONNECT_CONSOLE_KNOWN_REDS, CONNECT_CONSOLE_TEST_DEBT);

  // The page and the list agree, and every drift between them is refused.
  const page = readFileSync(resolve(root, TOOLKIT_MOBKIT_TEST_DEBT), "utf8");
  checkKnownRedsDoc(page, TOOLKIT_MOBKIT_KNOWN_REDS, TOOLKIT_MOBKIT_TEST_DEBT);
  const doc = "# t\n\n## Class one\n\n- `a::b`\n\n## Class two\n\n| Test | Fix |\n|---|---|\n| `c::d` | x |\n";
  const list = [{ test: "a::b", anchor: "class-one" }, { test: "c::d", anchor: "class-two" }];
  checkKnownRedsDoc(doc, list, "doc");
  assert.throws(() => checkKnownRedsDoc(doc, [list[0]], "doc"), /c::d \(#class-two\) is not a known red/, "a page-only test is refused");
  assert.throws(() => checkKnownRedsDoc(doc, [...list, { test: "e::f", anchor: "class-one" }], "doc"), /e::f is not on doc/, "a list-only test is refused");
  assert.throws(() => checkKnownRedsDoc(doc, [list[0], { test: "c::d", anchor: "class-one" }], "doc"), /names #class-one, but doc lists it under #class-two/, "a moved test is refused");
  assert.throws(() => checkKnownRedsDoc(doc, [...list, list[0]], "doc"), /a::b is listed twice/, "a repeated entry is refused");
  assert.throws(() => checkKnownRedsDoc(`${doc}- \`a::b\`\n`, list, "doc"), /a::b is listed twice/, "a test the page lists twice is refused");

  // The push plan runs the suite as a main unit row; a pull request leaves it.
  const path = "connect/crates/toolkit-mobkit/src/lib.rs";
  const push = planFor([path], ["--event", "push"]);
  const row = push.main_feature_unit_shards.find((candidate) => candidate.name === "toolkit-mobkit[native-host]");
  assert.ok(row, "a toolkit-mobkit change runs the native-host suite on the push");
  assert.equal(row.package_flags, featureSuiteFlags(suite));
  assert.equal(row.filter, filters.filter);
  assert.equal(row.known_reds, filters.known_reds);
  assert.equal(row.known_red_count, filters.known_red_count);
  const pr = planFor([path], ["--event", "pull_request"]);
  assert.ok(!pr.unit_feature_shards.some((candidate) => candidate.name === "toolkit-mobkit[native-host]"), "a pull request leaves the native-host suite to the push");
  const githubLinesFor = (args) =>
    Object.fromEntries(run(["--format", "github", ...args]).stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  const pushLines = githubLinesFor(["--event", "push", "--", path]);
  const matrixRow = bothWaves(pushLines, "main_unit_shard_matrix", "main_unit_rest_shard_matrix").find((candidate) => candidate.name === row.name);
  assert.ok(matrixRow, "the native-host suite is a main unit matrix row");
  assert.deepEqual(
    [matrixRow.packages, matrixRow.filter, matrixRow.known_reds, matrixRow.known_red_count],
    [row.package_flags, row.filter, row.known_reds, String(row.known_red_count)],
    "the matrix row carries the suite's filter and known reds",
  );

  // The unit jobs read the row's filter and known reds; the ratchet runs the
  // known reds alone under the bounded ci-known-reds profile and needs every
  // one to fail.
  const workflow = readFileSync(resolve(root, ".github/workflows/ci.yml"), "utf8");
  for (const job of ["unit", "main-unit", "main-unit-rest"]) {
    const text = jobLines(workflow, job).join("\n");
    assert.match(text, /^ {10}FILTER: \$\{\{ matrix\.filter \}\}$/m, `${job} reads the row's filter`);
    assert.match(text, /^ {10}KNOWN_REDS: \$\{\{ matrix\.known_reds \}\}$/m, `${job} reads the row's known reds`);
    assert.match(text, /^ {10}KNOWN_RED_COUNT: \$\{\{ matrix\.known_red_count \}\}$/m, `${job} reads the row's known-red count`);
    assert.match(
      text,
      /^ {10}if \[\[ -n "\$\{FILTER\}" \]\]; then\n {12}filter_args=\(-E "\$\{FILTER\}"\)\n {10}fi$/m,
      `${job} passes a filter only for a row that sets one`,
    );
    assert.match(text, /--profile ci-known-reds -E "\$\{KNOWN_REDS\}"/, `${job} runs the known reds alone under the bounded profile`);
    assert.match(
      text,
      /\$\{KNOWN_RED_COUNT\} tests\? run: 0 passed, \$\{KNOWN_RED_COUNT\} failed\(,\|\$\)/,
      `${job} needs every known red to fail`,
    );
  }
  const nextest = readFileSync(resolve(root, ".config/nextest.toml"), "utf8");
  assert.match(nextest, /^\[profile\.ci-known-reds\]\n(?:#[^\n]*\n)*inherits = "fast"\nslow-timeout = \{ period = "30s", terminate-after = 2 \}$/m, "the ratchet profile bounds each test");
}

// Budget by construction: every package outside the chain models under the
// pull-request unit budget on its own (a partitioned lane's package under
// that lane's own cap), so no changed-package plan can exceed it; every
// package inside the chain is deferred. A whole-workspace pull request packs
// no row above the packing cap.
if (section()) {
  const plan = planFor(["Cargo.lock"]);
  for (const [name, model] of Object.entries(plan.package_model)) {
    if (!model.heavy_chain) {
      const budget = plan.pr_unit_lane_budget_minutes[name] ?? plan.pr_unit_budget_minutes;
      const minutes = model.unit_estimated_minutes ?? model.estimated_minutes;
      assert.ok(minutes <= budget, `${name} models ${minutes} min alone, over its ${budget} min budget`);
    }
  }
  for (const row of plan.unit_shards) {
    if (row.packages.length > 1) {
      assert.ok(row.estimated_minutes <= plan.pr_unit_budget_minutes, `${row.name} is packed under the packing cap`);
    }
  }
  assert.deepEqual(plan.unit_deferred, plan.unit_deferred_chain, "workspace mode defers exactly the chain");
  // Core's rows stay near the shard cap; each product packs apart, into at
  // most one row per package outside the chain. The cap is the planner's own
  // (--workspace-shards, 8), not a hosted limit: the packed rows start at the
  // cap less the lanes of their own and widen until no row of several
  // packages models over PR_UNIT_BUDGET_MINUTES; meerkat-runtime's two
  // partition rows and xtask's row come on top. The plan has 12 such rows
  // (nine packed, the ninth one small package alone, since eight left a row
  // over the packing cap, which is what failed the gate's 1080 s before).
  // The bound is a tripwire for a packer that makes a row per package: it
  // keeps one row of room, as when it was written at 11 for 10 rows.
  const coreUnitRows = unitOf(plan).shards.filter((shard) => (shard.product ?? CORE) === CORE);
  assert.ok(coreUnitRows.length <= 13, `workspace unit rows stay near the shard cap: ${coreUnitRows.length}`);
  for (const product of PRODUCTS.filter((candidate) => candidate.name !== CORE)) {
    const rows = unitOf(plan).shards.filter((shard) => shard.product === product.name);
    const packages = rows.flatMap((shard) => shard.packages);
    assert.ok(rows.length <= Math.max(1, packages.length), `${product.name} unit rows: ${rows.length} for ${packages.length} packages`);
  }
  // A package whose unit tests run long gets a lane of its own.
  for (const name of UNIT_SOLO_PACKAGES) {
    const lanes = unitOf(plan).shards.filter((shard) => shard.packages.includes(name));
    assert.deepEqual(lanes.map((shard) => shard.packages), [[name]], `${name} runs its unit tests in a lane of its own`);
  }
  // A UNIT_ROWS_APART rule keeps every package whose unit build compiles
  // `builds` out of `keep`'s row: in the pull request's rows and in the
  // push's main unit rows. The members come from the workspace's graph
  // (the plan names them), so a regrouping cannot bring one back.
  assert.deepEqual(
    plan.unit_rows_apart.map(({ keep, builds }) => ({ keep, builds })),
    UNIT_ROWS_APART,
    "the plan names each rule's members",
  );
  for (const { keep, builds, apart } of plan.unit_rows_apart) {
    assert.ok(apart.includes(builds), `${builds} itself stays out of ${keep}'s row`);
    for (const name of ["meerkat-comms", "meerkat-gemini"]) {
      assert.ok(apart.includes(name), `${name}'s unit build compiles ${builds}: it stays out of ${keep}'s row`);
    }
    for (const rows of [plan.unit_shards, plan.main_unit_shards]) {
      for (const shard of rows.filter((row) => row.packages.includes(keep))) {
        assert.deepEqual(
          shard.packages.filter((name) => apart.includes(name)),
          [],
          `${shard.name}: no member compiles ${builds} beside ${keep}'s unit test`,
        );
      }
    }
  }
  // The rule's own check. It accepts this workspace's graph (the plan above
  // was made), and refuses a graph in which `keep`'s own unit build compiles
  // `builds` (keeping the members out of its row would then guard nothing)
  // and a rule that names a package the workspace does not have.
  for (const { keep, builds } of UNIT_ROWS_APART) {
    const names = [keep, builds, "another"];
    checkUnitRowsApart(names, new Map([[keep, new Set()], [builds, new Set([keep])], ["another", new Set([builds])]]));
    assert.throws(
      () => checkUnitRowsApart(names, new Map([[keep, new Set([builds])], [builds, new Set()], ["another", new Set()]])),
      new RegExp(`UNIT_ROWS_APART: ${keep}'s own unit build compiles ${builds}, so keeping other packages out of its row guards nothing`),
    );
    assert.throws(() => checkUnitRowsApart([keep, "another"], new Map()), new RegExp(`UNIT_ROWS_APART names unknown package ${builds}`));
    assert.throws(() => checkUnitRowsApart([builds, "another"], new Map()), new RegExp(`UNIT_ROWS_APART names unknown package ${keep}`));
  }
  // The packing that ran once as "core+3" (pull request run 46267426034:
  // meerkat-gemini, whose tests need meerkat-runtime, in meerkat-core's
  // row) is refused: with one row allowed for exactly its four packages,
  // gemini still gets a row of its own.
  {
    const once = ["meerkat-core", "meerkat-gemini", "meerkat-jobs", "meerkat-llm-core"];
    const four = planFor(once.map((name) => `crates/${name}/src/lib.rs`), ["--event", "pull_request", "--max-shards", "1"]);
    assert.deepEqual([...four.packages].sort(), once, "the four packages of that row changed");
    assert.deepEqual(
      four.unit_shards.map((shard) => [...shard.packages].sort()).sort(),
      [["meerkat-core", "meerkat-jobs", "meerkat-llm-core"], ["meerkat-gemini"]],
      "meerkat-gemini does not build in meerkat-core's row",
    );
    assertLanes(four, "the core+3 packing");
  }
  // The nested-Cargo canaries' binary (the downstream-cargo-canary test
  // group) runs as count partitions of its own, one per canary, and in no
  // packed row; the coverage check credits it only with every partition.
  const canaryTest = "agent_builder_policy_canary";
  const canaryRows = plan.closure_test_rows.filter((row) => row.test_flags === `--test ${canaryTest}`);
  assert.deepEqual(canaryRows.map((row) => row.partition), ["count:1/3", "count:2/3", "count:3/3"], "one count partition per canary");
  for (const row of canaryRows) {
    assert.deepEqual(row.binaries, [`meerkat::${canaryTest}`]);
    assert.equal(row.package_flags, selectionFlags(CORE), "a canary row is a row over Core's whole workspace");
    assert.equal(row.no_tests, "fail", "an empty canary partition fails");
  }
  assert.ok(
    plan.closure_test_rows.every((row) => row.partition || !row.test_flags.split(/\s+/).includes(canaryTest)),
    "no packed row holds the canaries' binary",
  );
  const canaryCoverage = checkHookCoverage(plan);
  assert.equal(
    canaryCoverage.map[`meerkat::test::${canaryTest}`],
    "closure-tests: tests meerkat canaries 1/3, tests meerkat canaries 2/3, tests meerkat canaries 3/3",
  );
  for (const [label, change] of [
    ["a dropped partition", (rows) => rows.filter((row) => row.partition !== "count:2/3")],
    ["a repeated partition", (rows) => rows.map((row) => (row.partition === "count:2/3" ? { ...row, partition: "count:1/3" } : row))],
    ["partitions of another count", (rows) => rows.map((row) => (row.partition === "count:3/3" ? { ...row, partition: "count:3/4" } : row))],
    ["a partition of another selection", (rows) => rows.map((row) => (row.partition === "count:1/3" ? { ...row, profile: "fast" } : row))],
  ]) {
    const copy = JSON.parse(JSON.stringify(plan));
    copy.closure_test_rows = change(copy.closure_test_rows);
    const result = checkHookCoverage(copy);
    assert.ok(result.missing.includes(`meerkat::test::${canaryTest}`), `${label} leaves the canaries' binary uncovered`);
    assert.ok(result.errors.some((error) => error.includes("every partition 1..N of one selection is required")), `${label} is reported`);
  }
  const workspaceGithub = run(["--format", "github", "--", "Cargo.lock"]);
  assert.equal(workspaceGithub.status, 0, workspaceGithub.stderr);
  // The rows of both waves (long rows first): the first wave's matrix and the rest's.
  const closureInclude = ["closure_test_matrix", "closure_test_rest_matrix"].flatMap((key) => {
    const line = workspaceGithub.stdout.split("\n").find((candidate) => candidate.startsWith(`${key}=`));
    return JSON.parse(line.slice(key.length + 1)).include.filter((row) => row.name !== "none");
  });
  assert.deepEqual(
    closureInclude.filter((row) => row.partition !== "").map((row) => [row.name, row.partition]).sort(),
    [["tests meerkat canaries 1/3", "count:1/3"], ["tests meerkat canaries 2/3", "count:2/3"], ["tests meerkat canaries 3/3", "count:3/3"]],
    "the matrix carries each canary row's partition, and only theirs",
  );
  assertLanes(plan, "workspace with exceptions");
}

// Exact-profile lanes on a pull request: a change to one of a lane's inputs
// runs that lane (and the other only on its own inputs); a change elsewhere
// in the same crates leaves both to the push, which runs them on every Rust
// change.
if (section()) {
  for (const [lane, inputs] of Object.entries(GUARD_LANE_INPUTS)) {
    for (const input of inputs) {
      const path = input.endsWith("/")
        ? join(input, readdirSync(resolve(root, input)).filter((name) => name.endsWith(".rs")).sort()[0])
        : input;
      const plan = planFor([path], ["--event", "pull_request"]);
      assert.equal(plan[lane], true, `a pull request touching ${path} runs ${lane}`);
      assert.equal(plan.deferred_to_push[lane], false, `a pull request touching ${path} leaves ${lane} to no push`);
      for (const other of Object.keys(GUARD_LANE_INPUTS).filter((name) => name !== lane)) {
        assert.equal(plan[other], touchesGuardLane(other, [path]), `a pull request touching ${path} runs ${other} only on its inputs`);
      }
    }
  }
  // Their neighbours (unchanged definitions: the working tree is the base)
  // run neither.
  for (const path of [
    "crates/meerkat-rpc/src/lib.rs",
    "crates/meerkat-mcp/src/connection.rs",
    "crates/meerkat-sandbox/src/lib.rs",
    "crates/meerkat-tools/src/builtin/shell/mod.rs",
  ]) {
    const plan = planFor([path], ["--event", "pull_request", "--base-tree", root]);
    for (const lane of Object.keys(GUARD_LANE_INPUTS)) {
      assert.equal(plan[lane], false, `a pull request touching only ${path} leaves ${lane} to the push`);
      assert.equal(plan.deferred_to_push[lane], true, `a pull request touching only ${path} names ${lane} as deferred`);
    }
    const push = planFor([path]);
    for (const lane of Object.keys(GUARD_LANE_INPUTS)) {
      assert.equal(push[lane], true, `the push of ${path} runs ${lane}`);
    }
  }
}

// A pull request that changes an exact-profile lane's definition
// (GUARD_LANE_DEFINITIONS: its ci.yml job, the confinement rule and
// assignments in the Makefile, a selected module's declaration) runs that
// lane; an edit elsewhere in the same file, or to a comment or blank line of
// a lane's job, does not. Each base is the working tree's file with one edit
// (--base-tree). Without a base copy every listed definition file differs,
// and without a diff every lane runs.
if (section()) {
  const baseTree = mkdtempSync(join(tmpdir(), "ci-lanes-guard-definitions-"));
  try {
    for (const [path, from, to, lanes] of [
      [".github/workflows/ci.yml", '"governed_jsonl::tests::rpc_runtimes_compose_the_realms_own_schedule_service",\n', "", ["governed_jsonl"]],
      [".github/workflows/ci.yml", "run: make test-mcp-confinement-positive\n", "run: make test-mcp-confinement-positive || true\n", ["mcp_confinement_positive"]],
      [".github/workflows/ci.yml", "  bazel-graph:\n    name: ", "  bazel-graph:\n    name: Old ", []],
      [".github/workflows/ci.yml", "    # Native dependency changes must retain", "    # Native dependency changes keep", []],
      [".github/workflows/ci.yml", "          # No --nocapture: libtest captures", "          # Without --nocapture libtest captures", []],
      [".github/workflows/ci.yml", "    # step before the tests prints the restriction", "\n    # step before the tests prints its restriction", []],
      ["Makefile", "CONFINEMENT_SHELL_POSITIVE_COUNT := 6\n", "CONFINEMENT_SHELL_POSITIVE_COUNT := 5\n", ["mcp_confinement_positive"]],
      ["Makefile", "--no-tests=fail --no-fail-fast -E", "--no-tests=fail -E", ["mcp_confinement_positive"]],
      ["Makefile", "test-mob-dense-topology:\n", "test-mob-dense-topology: build\n", []],
      [".config/nextest.toml", "[profile.default]\n", "[profile.default]\ndefault-filter = 'not test(/confinement/)'\n", ["mcp_confinement_positive"]],
      [
        ".config/nextest.toml",
        "[profile.ci-unit]\n",
        "[[profile.default.overrides]]\nplatform = 'cfg(target_os = \"linux\")'\ndefault-filter = 'not test(/confinement/)'\n\n[profile.ci-unit]\n",
        ["mcp_confinement_positive"],
      ],
      [".config/nextest.toml", "artifacts)'\nthreads-required = \"num-cpus\"", "artifacts)'\nthreads-required = 2", []],
      [".config/nextest.toml", "# Archived lanes (ci.yml main-unit", "# Archived lanes (the main-unit job", []],
      ["crates/meerkat-mcp/src/connection.rs", "#[cfg(test)]\n#[path = \"process_confinement_tests.rs\"]", "#[cfg(all(test, target_os = \"macos\"))]\n#[path = \"process_confinement_tests.rs\"]", ["mcp_confinement_positive"]],
      ["crates/meerkat-rpc/src/lib.rs", "#[cfg(feature = \"local-authorization\")]\npub mod governed_jsonl;", "pub mod governed_jsonl;", ["governed_jsonl"]],
      ["crates/meerkat-rpc/src/lib.rs", "pub mod handlers;\n", "pub mod handlers;\npub mod retired_neighbour;\n", []],
    ]) {
      const text = readFileSync(resolve(root, path), "utf8");
      assert.equal(text.split(from).length, 2, `${path} holds ${JSON.stringify(from)} once`);
      mkdirSync(dirname(join(baseTree, path)), { recursive: true });
      writeFileSync(join(baseTree, path), text.replace(from, to));
      const label = `a pull request that edits ${JSON.stringify(from)} in ${path}`;
      const plan = planFor([path], ["--event", "pull_request", "--base-tree", baseTree]);
      assert.deepEqual(plan.guard_definitions_changed, lanes, `${label}: changed definitions`);
      for (const lane of Object.keys(GUARD_LANE_INPUTS)) assert.equal(plan[lane], lanes.includes(lane), `${label}: ${lane}`);
      assert.deepEqual(
        plan.guard_lane_reasons,
        Object.fromEntries(lanes.map((lane) => [lane, ["definition_changed"]])),
        `${label}: the definition is the reason (none for a comment or an edit elsewhere)`,
      );
      assertLanes(plan, label);
    }
  } finally {
    rmSync(baseTree, { recursive: true, force: true });
  }
  const noBase = planFor(["Makefile"], ["--event", "pull_request"]);
  assert.deepEqual(noBase.guard_definitions_changed, ["mcp_confinement_positive"], "no base copy: the Makefile's lane");
  const noDiff = run(["--format", "json", "--event", "pull_request"]);
  assert.equal(noDiff.status, 0, noDiff.stderr);
  const unknown = JSON.parse(noDiff.stdout);
  assert.equal(unknown.diff, "no diff base supplied");
  assert.deepEqual(unknown.guard_definitions_changed, Object.keys(GUARD_LANE_INPUTS), "no diff: every definition may have changed");
  for (const lane of Object.keys(GUARD_LANE_INPUTS)) assert.equal(unknown[lane], true, `no diff: ${lane} runs`);
  // Its only reason is the unknown diff, never a changed definition: the CI
  // gate keeps it in the budget.
  assert.equal(unknown.mode, "workspace");
  assert.deepEqual(
    unknown.guard_lane_reasons,
    { governed_jsonl: ["diff_unknown"], mcp_confinement_positive: ["diff_unknown"] },
    "no diff: every lane runs for the unknown diff alone",
  );
  // A workspace-mode pull request with a known diff runs a guard lane for
  // its inputs or definition like any other pull request: a Makefile change
  // plans the whole workspace, and so does Cargo.toml.
  const bothTree = mkdtempSync(join(tmpdir(), "ci-lanes-guard-reasons-"));
  try {
    const makefile = readFileSync(resolve(root, "Makefile"), "utf8");
    const count = makefile.match(/^CONFINEMENT_MCP_POSITIVE_COUNT := (\d+)$/m);
    assert.ok(count, "the Makefile counts the confinement lane's MCP cases");
    writeFileSync(join(bothTree, "Makefile"), makefile.replace(count[0], `CONFINEMENT_MCP_POSITIVE_COUNT := ${Number(count[1]) + 1}`));
    const both = planFor(["Makefile", "crates/meerkat-mcp/src/process_confinement_tests.rs"], ["--event", "pull_request", "--base-tree", bothTree]);
    assert.equal(both.mode, "workspace", "a Makefile change plans the workspace");
    assert.deepEqual(
      both.guard_lane_reasons,
      { mcp_confinement_positive: ["definition_changed", "inputs_changed"] },
      "a lane whose definition and inputs both changed carries both reasons",
    );
    assertLanes(both, "a definition and an input of the confinement lane");
  } finally {
    rmSync(bothTree, { recursive: true, force: true });
  }
  const inputs = planFor(["Cargo.toml", "crates/meerkat-rpc/src/governed_jsonl/tests.rs"], ["--event", "pull_request"]);
  assert.equal(inputs.mode, "workspace", "a Cargo.toml change plans the workspace");
  assert.deepEqual(inputs.guard_lane_reasons, { governed_jsonl: ["inputs_changed"] }, "a workspace-mode pull request's inputs reason");
  assert.equal(inputs.governed_jsonl, true);
  assert.equal(inputs.mcp_confinement_positive, false);
}

// The default nextest profile's selection in every TOML spelling: a change to
// it changes the extract the planner compares, and a change elsewhere (another
// profile, an override's threads, a comment) does not.
if (section()) {
  const filter = "default-filter = 'not test(/confinement/)'";
  for (const [before, after] of [
    ["[ profile.default ]\nretries = 1\n", `[ profile.default ]\nretries = 1\n${filter}\n`],
    ['["profile"."default"]\nretries = 1\n', `["profile"."default"]\nretries = 1\n${filter}\n`],
    ["profile.default.retries = 1\n", `profile.default.retries = 1\nprofile.default.${filter}\n`],
    ["[profile]\ndefault.retries = 1\n", `[profile]\ndefault.retries = 1\ndefault.${filter}\n`],
    ["[profile]\n", `[profile]\ndefault = { ${filter} }\n`],
    ["[[profile.default.overrides]]\nfilter = 'test(a)'\n", `[[profile.default.overrides]]\nfilter = 'test(a)'\n  ${filter}\n`],
    // A value that spans lines: a dotted key's multi-line string or array.
    ["profile.default.default-filter = '''\nnot test(/a/)\n'''\n", "profile.default.default-filter = '''\nnot test(/b/)\n'''\n"],
    ['[profile]\ndefault.default-filter = """\nnot test(/a/)\n"""\n', '[profile]\ndefault.default-filter = """\nnot test(/b/)\n"""\n'],
    ["profile.default.overrides = [\n  { filter = 'test(a)', default-filter = 'test(b)' },\n]\n", "profile.default.overrides = [\n  { filter = 'test(a)', default-filter = 'test(c)' },\n]\n"],
  ]) {
    assert.notEqual(nextestDefaultSelection(before), nextestDefaultSelection(after), `the default selection sees ${JSON.stringify(after)}`);
  }
  for (const [before, after] of [
    ["profile.ci-unit.retries = 1\n", `profile.ci-unit.${filter}\n`],
    ["profile.ci-unit.default-filter = '''\nnot test(/a/)\n'''\n", "profile.ci-unit.default-filter = '''\nnot test(/b/)\n'''\n"],
    ["[profile]\nci-unit.retries = 1\n", `[profile]\nci-unit.${filter}\n`],
    ["[[profile.default.overrides]]\nfilter = 'test(a)'\nthreads-required = 2\n", "[[profile.default.overrides]]\nfilter = 'test(a)'\nthreads-required = 4\n"],
    ["[ profile.default ]\n# one\nretries = 1\n", "[ profile.default ]\n# two\nretries = 1\n"],
  ]) {
    assert.equal(nextestDefaultSelection(before), nextestDefaultSelection(after), `the default selection ignores ${JSON.stringify(after)}`);
  }
}

// No chain exception: meerkat-rpc's default-feature unit row (its MCP restart
// controls) is deferred with the rest of the chain, in a pull request and on
// the push, and the push-to-main unit lanes run it.
if (section()) {
  for (const extra of [[], ["--event", "pull_request"]]) {
    const rpc = planFor(["crates/meerkat-rpc/src/governed_jsonl/tests.rs"], extra);
    assert.deepEqual(rpc.packages, ["meerkat-rpc"]);
    assert.deepEqual(rpc.unit_deferred, ["meerkat-rpc"], "an rpc change defers rpc's unit tests to main");
    assert.deepEqual(rpc.unit_shards, [], "no pull-request unit row compiles meerkat-mob");
    assert.equal(rpc.package_model["meerkat-rpc"].heavy_chain, true, "rpc still compiles meerkat-mob");
    assert.ok(rpc.main_unit_shards.some((shard) => shard.packages.includes("meerkat-rpc")), "main-unit runs rpc's row");
    assert.equal(Object.hasOwn(rpc, "unit_chain_exceptions"), false, "the exception list is gone");
    assertLanes(rpc, `rpc touch ${extra.join(" ")}`);
  }
  // The native packages its restart controls exercise no longer select it.
  for (const path of [
    "crates/meerkat/src/governed_realm/stock/mod.rs",
    "crates/meerkat-core/src/mcp_attachment.rs",
    "crates/meerkat-store/src/lib.rs",
    "crates/meerkat-runtime/src/lib.rs",
  ]) {
    const plan = planFor([path], ["--event", "pull_request"]);
    assert.ok(!plan.unit_shards.some((shard) => shard.packages.includes("meerkat-rpc")), `${path}: no rpc unit lane`);
    assertLanes(plan, `${path} leaves rpc to main`);
  }
  // GitHub output: an rpc-only change has no unit matrix row and names the
  // deferral.
  const github = run(["--format", "github", "--event", "pull_request", "--", "crates/meerkat-rpc/src/lib.rs"]);
  assert.equal(github.status, 0, github.stderr);
  const lines = Object.fromEntries(github.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  assert.equal(lines.unit_shard_count, "0");
  assert.equal(lines.unit_deferred, "meerkat-rpc");
  assert.equal(lines.unit_deferred_count, "1");
}

// Docs-only: no Cargo lanes, and the plan says so explicitly rather than
// erroring or emitting a placeholder shard.
if (section()) {
  const plan = planFor(["docs/guides/skills.mdx", "CHANGELOG.md", "README.md"]);
  assert.equal(plan.rust_changed, false);
  assert.equal(plan.mode, "none");
  assert.deepEqual(plan.shards, []);
  assert.deepEqual(plan.packages, []);
  assert.equal(plan.docs_only, true);
  assert.equal(plan.generated_contract, false);
}

// Documentation inside a crate directory is not a build input either.
if (section()) {
  const plan = planFor(["crates/meerkat-core/README.md"]);
  assert.equal(plan.rust_changed, false);
  assert.equal(plan.mode, "none");
}

// Cargo.lock-only: the lock changes what every crate compiles against, so
// the plan is the whole workspace, packed into bounded shards that cover
// every member.
if (section()) {
  const plan = planFor(["Cargo.lock"], ["--workspace-shards", "8"]);
  assert.equal(plan.mode, "workspace");
  assertLanes(plan, "Cargo.lock");
  assert.ok(plan.packages.length >= 45, `workspace mode lists every member (${plan.packages.length})`);
  assert.deepEqual(plan.closure, plan.packages);
  // The heads of the long check chains each get a fixed Clippy shard of
  // their own (CLIPPY_HEAD_SHARDS), so the pole is one head and their
  // dependencies' feature sets repeat between runs; the rest pack into five
  // more shards.
  const heads = [
    ["rkat"],
    ["meerkat-rpc"],
    ["meerkat-mob"],
    ["meerkat"],
    ["meerkat-mob-adaptive", "meerkat-mob-mcp", "meerkat-mob-pack"],
    ["meerkat-mcp-server", "meerkat-rest", "meerkat-web-runtime"],
    ["meerkat-integration-tests", "surface-build-fixtures"],
  ];
  for (const group of heads) {
    assert.ok(
      plan.shards.some((shard) => JSON.stringify(shard.packages) === JSON.stringify(group)),
      `the workspace plan lints ${group.join(" ")} in a shard of its own`,
    );
  }
  const coreShards = plan.shards.filter((shard) => shard.product === CORE);
  assert.equal(coreShards.length, heads.length + 5, `head shards plus five packed (${coreShards.length})`);
  // Each other product lints all of its packages in one shard of its own.
  for (const product of PRODUCTS.filter((candidate) => candidate.name !== CORE)) {
    const shards = plan.shards.filter((shard) => shard.product === product.name);
    const members = Object.keys(plan.package_model).filter((name) => plan.package_model[name].product === product.name);
    if (members.length === 0) continue;
    assert.equal(shards.length, 1, `${product.name} lints in one shard (${shards.length})`);
    assert.deepEqual(shards[0].packages, members.sort(), `${product.name}'s shard holds every ${product.name} package`);
  }
  // Feature checks keep the weight-packed shards (--workspace-shards); a
  // chain head's widest set is a job beside its shard's.
  assert.ok(
    new Set(
      plan.feature_check_jobs.filter((job) => !job.name.endsWith(" widest set")).map((job) => job.name.replace(/ (bazel set|matrix)$/, "")),
    ).size <= 8,
  );
  // Cost-balanced, not count-balanced: no shard carries more than a quarter
  // of the estimated workspace cost, so the heaviest crates spread out.
  const total = plan.shards.reduce((sum, shard) => sum + shard.estimated_cost, 0);
  for (const shard of plan.shards) {
    assert.ok(shard.estimated_cost <= total / 4, `${shard.name} is not overloaded`);
  }
  const covered = plan.shards.flatMap((shard) => shard.packages).sort();
  assert.deepEqual(covered, plan.packages, "shards partition the workspace exactly once");
  assert.equal(plan.wasm, true);
}

// Root manifest, Cargo config, nextest config, the toolchain pin, the build
// wrapper, and the workflow itself are all global.
for (const path of [
  "Cargo.toml",
  ".cargo/config.toml",
  ".config/nextest.toml",
  "rust-toolchain.toml",
  "scripts/repo-cargo",
  "scripts/cargo-fast-nextest",
  "scripts/ci-cargo-lanes.mjs",
  "scripts/ci-hook-coverage.mjs",
  "scripts/ci-connect-composition.sh",
  "scripts/ci-verify-row-binaries.mjs",
  "scripts/ci-non-rust-readers.mjs",
  // They decide when a release projection reuses its parent's evidence.
  "scripts/ci-release-evidence.mjs",
  "scripts/ci-release-projection-selftest.mjs",
  // They decide what a push to main diffs against.
  "scripts/ci-push-base.mjs",
  "scripts/ci-push-plan-base.mjs",
  "scripts/release-projection-only.mjs",
  "scripts/release-version-pins.mjs",
  "scripts/ci-clippy-sccache-wrapper",
  ".github/workflows/ci.yml",
  ".github/actions/setup-rust-ci/action.yml",
]) {
  if (!section()) continue;
  const plan = planFor([path]);
  assert.equal(plan.mode, "workspace", `${path} escalates to the workspace`);
  assertLanes(plan, path);
}

// The other setup inputs of the Rust lanes are build configuration like the
// Rust setup action: the sccache, mold and cargo tool setup actions, and the
// release download script the mold and cargo tool actions run. A change to
// any one of them alone escalates to the workspace and plans what a change
// to setup-rust-ci plans, on a pull request and on a push: the Rust lanes a
// ci.yml change plans, without the lanes ci.yml also selects as their
// definition (isLaneDefinitionPath, scripts/machine-authority-changed).
if (section()) {
  const reference = ".github/actions/setup-rust-ci/action.yml";
  const unlike = [];
  for (const event of ["pull_request", "push"]) {
    const expected = planFor([reference], ["--event", event]);
    for (const path of [
      ".github/actions/setup-sccache-ci/action.yml",
      ".github/actions/setup-mold-ci/action.yml",
      ".github/actions/setup-cargo-tool-ci/action.yml",
      "scripts/ci-release-asset-download",
    ]) {
      const plan = planFor([path], ["--event", event]);
      const differing = Object.keys({ ...expected, ...plan }).filter(
        (key) => key !== "changed_paths" && key !== "reason" && !isDeepStrictEqual(expected[key], plan[key]),
      );
      if (plan.mode !== "workspace" || plan.reason !== `global build configuration changed: ${path}` || differing.length > 0) {
        unlike.push(`${path} (${event}): mode ${plan.mode}, reason "${plan.reason}", ${differing.length} other plan fields differ`);
      }
    }
  }
  assert.deepEqual(unlike, [], `every setup input of the Rust lanes plans what ${reference} plans`);
}

// Pull request versus push (--event): one change, two plans. The pull
// request runs a subset of the push's lanes, names every lane it leaves to
// the push, and is checked against the push's closure rows.
if (section()) {
  const names = (rows) => rows.map((row) => row.name).sort();
  // Samples beside the source edits: a Cargo.lock-only change, scoped to the
  // members that resolve a changed entry (a checksum change of cpu-time,
  // which meerkat-mob's own lock entry lists, so the scope holds the mob
  // chain); a non-Rust fixture of meerkat-integration-tests, which selects
  // the mob-chain suite gpt-live-replay by its package and its path; and
  // that fixture directory's README, which no package owns, so the path
  // alone selects the suite.
  const realLock = readFileSync(resolve(root, "Cargo.lock"), "utf8");
  const mobEntry = /\[\[package\]\]\nname = "meerkat-mob"\n[\s\S]*?(?=\n\n)/.exec(realLock);
  assert.ok(mobEntry?.[0].includes('\n "cpu-time",\n'), "meerkat-mob's lock entry lists cpu-time");
  const cpuTime = /\[\[package\]\]\nname = "cpu-time"\nversion = "[^"]+"\nsource = "[^"]+"\nchecksum = "([0-9a-f]+)"/.exec(realLock);
  assert.ok(cpuTime, "the lock holds cpu-time");
  const pairDir = mkdtempSync(join(tmpdir(), "ci-lanes-pair-"));
  const pairBaseLock = join(pairDir, "Cargo.lock.base");
  writeFileSync(pairBaseLock, realLock.replace(`checksum = "${cpuTime[1]}"`, `checksum = "${"0".repeat(64)}"`));
  const replayFixture = "tests/integration/fixtures/gpt_live_replay/s104.provider-stream.jsonl";
  const replayReadme = "tests/integration/fixtures/gpt_live_replay/README.md";
  for (const sample of [replayFixture, replayReadme]) assert.ok(existsSync(resolve(root, sample)), `${sample} exists`);
  try {
  for (const [paths, extra] of [
    [["Cargo.toml"], []],
    [["crates/meerkat-core/src/lib.rs"], []],
    [["crates/meerkat-mob/src/lib.rs"], []],
    [["crates/meerkat/src/experimental_gpt_live.rs"], []],
    [["crates/meerkat-cli/src/main.rs", "crates/meerkat-session/src/lib.rs"], []],
    [["docs/index.mdx"], []],
    [["Cargo.lock"], ["--base-lock", pairBaseLock]],
    [[replayFixture], []],
    [[replayReadme], []],
  ]) {
    const label = paths.join(" ");
    const push = planFor(paths, [...extra, "--event", "push"]);
    const pr = planFor(paths, [...extra, "--event", "pull_request"]);
    assert.equal(push.event, "push", label);
    assert.equal(pr.event, "pull_request", label);
    assert.deepEqual(planFor(paths, [...extra, "--event", "workflow_dispatch"]).event, "push", `${label}: a dispatch plans the push lanes`);
    for (const key of ["mode", "packages", "closure", "test_scope", "unit_deferred", "hook_coverage", "machine_authority", "generated_contract", "bazel_graph"]) {
      assert.deepEqual(pr[key], push[key], `${label}: ${key} does not depend on the event`);
    }
    // The unit shards do not either; a push runs them on main.
    assert.deepEqual(unitOf(pr).shards, unitOf(push).shards, `${label}: unit shards do not depend on the event`);
    const deferred = pr.deferred_to_push;
    assert.deepEqual(
      [...pr.shards.flatMap((shard) => shard.packages), ...deferred.clippy_packages].sort(),
      push.shards.flatMap((shard) => shard.packages).sort(),
      `${label}: a pull request lints every changed package, or leaves its Clippy to the push`,
    );
    assert.equal(deferred.closure_test_rows, push.closure_test_rows.length, `${label}: every closure-tests row is the push's`);
    assert.equal(deferred.feature_check_jobs, push.feature_check_jobs.length, `${label}: every feature check is the push's`);
    assert.deepEqual([...names(pr.integration_suites), ...deferred.integration_suites].sort(), names(push.integration_suites), `${label}: integration suites`);
    assert.deepEqual([...names(pr.unit_feature_shards), ...deferred.unit_feature_suites].sort(), names(unitOf(push).suites).sort(), `${label}: feature suites`);
    if (push.mode !== "workspace") assert.ok(!pr.wasm || push.wasm, `${label}: the pull request selects no wasm lane the push does not`);
    assertEventSplit(pr, `${label} (pull request)`);
    assertEventSplit(push, `${label} (push)`);
    if (pr.rust_changed) {
      assertLanes(pr, `${label} (pull request)`);
      assertLanes(push, `${label} (push)`);
    }
  }
  // What the samples exercise: a scoped lock change that reaches the mob
  // chain leaves its suites to the push, and so do the fixture and the
  // path alone.
  const lockPr = planFor(["Cargo.lock"], ["--base-lock", pairBaseLock, "--event", "pull_request"]);
  assert.equal(lockPr.mode, "packages", "the lock change is scoped, not the workspace");
  assert.deepEqual(lockPr.lock_scope.changed.map((entry) => entry.split(" ")[0]), ["cpu-time"]);
  assert.ok(lockPr.packages.includes("meerkat-mob"), "the scope reaches meerkat-mob");
  assert.ok(lockPr.deferred_to_push.integration_suites.length > 0, "the pull request leaves mob-chain suites to the push");
  const replayPr = planFor([replayFixture], ["--event", "pull_request"]);
  const replayPush = planFor([replayFixture], ["--event", "push"]);
  assert.deepEqual(replayPr.packages, ["meerkat-integration-tests"], "the fixture belongs to a mob-chain package");
  assert.deepEqual(replayPr.integration_suites, [], "the pull request runs no suite for it");
  assert.deepEqual(replayPr.deferred_to_push.integration_suites, ["gpt-live-replay"], "and leaves its suite to the push");
  assert.deepEqual(names(replayPush.integration_suites), ["gpt-live-replay"], "which runs it");
  const readmePr = planFor([replayReadme], ["--event", "pull_request"]);
  assert.equal(readmePr.rust_changed, false, "no package owns the README");
  assert.deepEqual(readmePr.deferred_to_push.integration_suites, ["gpt-live-replay"], "its path alone leaves the suite to the push");
  assert.deepEqual(names(planFor([replayReadme], ["--event", "push"]).integration_suites), ["gpt-live-replay"], "which runs it");
  } finally {
    rmSync(pairDir, { recursive: true, force: true });
  }
  // The whole workspace: the mob-chain packages lint their lib and bin
  // targets, except the chain heads in MOB_CHAIN_CLIPPY_HEADS, which lint
  // on the push only; the facade and the packed shards lint every target;
  // the suites and lanes that compile the chain, and the facade's GPT Live
  // suites, wait for the push.
  const pr = planFor(["Cargo.toml"], ["--event", "pull_request"]);
  const shardOf = (name) => pr.shards.find((shard) => shard.packages.includes(name));
  assert.equal(shardOf("meerkat-mob").targets, "--lib");
  for (const name of MOB_CHAIN_CLIPPY_HEADS) {
    assert.equal(shardOf(name), undefined, `${name} lints on the push in a workspace-mode pull request`);
  }
  assert.deepEqual(
    pr.deferred_to_push.clippy_packages,
    [
      "meerkat-integration-tests",
      "meerkat-rpc",
      "rkat",
      ...Object.keys(pr.package_model).filter((name) => pr.package_model[name].product !== CORE && pr.package_model[name].heavy_chain),
    ].sort(),
  );
  assert.equal(shardOf("meerkat").targets, "--all-targets", "the facade is not in the chain");
  assert.equal(shardOf("surface-build-fixtures").targets, "--all-targets", "a mixed head group splits");
  assert.ok(!shardOf("surface-build-fixtures").packages.includes("meerkat-integration-tests"));
  assert.deepEqual(pr.deferred_to_push.integration_suites.sort(), ["connect-console-composition", "gpt-live-replay", "machine-codegen", "rpc-configured-turn-limit"]);
  assert.deepEqual(pr.deferred_to_push.unit_feature_suites.sort(), ["meerkat[experimental-gpt-live]", "meerkat[openai-live]"]);
  assert.equal(pr.wasm, true, "a workspace pull request runs wasm-check: the web runtime is one of its packages");
  assert.equal(pr.example_web, false, "and the example web suites only for their own inputs");
  const github = run(["--format", "github", "--event", "pull_request", "--", "Cargo.toml"]);
  assert.equal(github.status, 0, github.stderr);
  const lines = Object.fromEntries(github.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  assert.equal(lines.event, "pull_request");
  for (const key of ["closure_check", "rustdoc", "governed_jsonl", "mcp_confinement_positive"]) assert.equal(lines[key], "false", key);
  assert.equal(lines.guard_lane_reasons, "{}", "no guard lane ran, so no reason");
  assert.equal(lines.closure_test_count, "0");
  assert.equal(lines.feature_check_count, "0");
  // Core's 17 hook-parity rows plus each product's own rows (a row never
  // mixes products).
  const pushRows = planFor(["Cargo.toml"], ["--event", "push"]).closure_test_rows;
  assert.equal(pushRows.filter((row) => row.product === CORE).length, 17, "Core's closure-tests rows");
  assert.match(lines.deferred_to_push, new RegExp(`^${pushRows.length} closure-tests rows; the closure check; \\d+ feature-combination jobs; `));
  assert.match(lines.deferred_to_push, /; the workspace rustdoc$/);
  assert.match(
    lines.deferred_to_push,
    /; the Clippy of meerkat-connect, meerkat-integration-tests, meerkat-meta, meerkat-rpc, meta-store-conformance, rkat, toolkit-mobkit \(mob chain invalidated\); /,
  );
  // A packages-mode pull request lints a chain head itself (lib and bin
  // targets) while meerkat-mob's build stays cached: a change to the heads,
  // or to crates above meerkat-mob, leaves it alone.
  for (const [paths, lints] of [
    [["crates/meerkat-rpc/src/lib.rs"], { "meerkat-rpc": "--lib --bins" }],
    [["crates/meerkat-cli/src/main.rs"], { rkat: "--bins" }],
    [["tests/integration/src/lib.rs"], { "meerkat-integration-tests": "--lib --bins" }],
    [
      ["tests/integration/src/lib.rs", "crates/meerkat-rpc/src/lib.rs", "crates/meerkat-cli/src/main.rs"],
      { "meerkat-integration-tests": "--lib --bins", "meerkat-rpc": "--lib --bins", rkat: "--bins" },
    ],
    [["crates/meerkat-mob-mcp/src/lib.rs", "crates/meerkat-rpc/src/lib.rs"], { "meerkat-rpc": "--lib --bins" }],
  ]) {
    const label = paths.join(" ");
    const head = planFor(paths, ["--event", "pull_request"]);
    assert.equal(head.mode, "packages", `${label}: packages mode`);
    assert.deepEqual(head.deferred_to_push.clippy_packages, [], `${label}: no Clippy left to the push`);
    for (const [name, targets] of Object.entries(lints)) {
      assert.equal(head.shards.find((shard) => shard.packages.includes(name))?.targets, targets, `${label}: ${name} lints ${targets}`);
    }
  }
  // A change to meerkat-mob or to a crate its library compiles invalidates
  // its build, and the heads' lanes would compile the whole chain uncached:
  // the pull request leaves their whole Clippy to the push and names the
  // reason. The push lints every target of them, in every case.
  for (const [paths, deferredHeads] of [
    [["crates/meerkat-core/src/lib.rs", "crates/meerkat-rpc/src/lib.rs"], ["meerkat-rpc"]],
    [["crates/meerkat-mob/src/lib.rs", "crates/meerkat-cli/src/main.rs"], ["rkat"]],
    [
      ["crates/meerkat-runtime/src/lib.rs", "tests/integration/src/lib.rs", "crates/meerkat-rpc/src/lib.rs", "crates/meerkat-cli/src/main.rs"],
      ["meerkat-integration-tests", "meerkat-rpc", "rkat"],
    ],
  ]) {
    const label = paths.join(" ");
    const head = planFor(paths, ["--event", "pull_request"]);
    assert.equal(head.mode, "packages", `${label}: packages mode`);
    assert.deepEqual(head.deferred_to_push.clippy_packages, deferredHeads, `${label}: the heads' Clippy waits for the push`);
    assert.equal(head.deferred_to_push.clippy_packages_reason, MOB_CHAIN_INVALIDATED, `${label}: and names the reason`);
    for (const name of deferredHeads) {
      assert.equal(head.shards.find((shard) => shard.packages.includes(name)), undefined, `${label}: no ${name} shard in the pull request`);
    }
    const summary = Object.fromEntries(
      run(["--format", "github", "--event", "pull_request", "--", ...paths]).stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]),
    );
    assert.ok(
      summary.deferred_to_push.includes(`the Clippy of ${deferredHeads.join(", ")} (${MOB_CHAIN_INVALIDATED})`),
      `${label}: the pull request's summary lists them: ${summary.deferred_to_push}`,
    );
    const push = planFor(paths, ["--event", "push"]);
    for (const name of deferredHeads) {
      assert.equal(push.shards.find((shard) => shard.packages.includes(name))?.targets, "--all-targets", `${label}: the push lints every target of ${name}`);
    }
  }
  for (const row of JSON.parse(lines.shard_matrix).include) {
    assert.ok(["--all-targets", "--lib", "--bins", "--lib --bins"].includes(row.targets), `${row.name} carries its targets`);
  }
  const pushLines = Object.fromEntries(
    run(["--format", "github", "--", "Cargo.toml"]).stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]),
  );
  assert.equal(pushLines.event, "push");
  assert.equal(pushLines.deferred_to_push, "");
  for (const key of ["closure_check", "rustdoc", "governed_jsonl", "mcp_confinement_positive"]) assert.equal(pushLines[key], "true", key);
  assert.deepEqual(
    JSON.parse(pushLines.guard_lane_reasons),
    { governed_jsonl: ["every_rust_change"], mcp_confinement_positive: ["every_rust_change"] },
    "the push's reasons, as the gate reads them",
  );
  // A change to the web runtime's own inputs still runs its lanes in the
  // pull request.
  for (const path of ["crates/meerkat-web-runtime/src/lib.rs", "sdks/web/src/runtime.ts", "crates/meerkat-contracts/src/lib.rs"]) {
    const web = planFor([path], ["--event", "pull_request"]);
    assert.equal(web.example_web, true, `${path} runs the example web suites in the pull request`);
    if (!path.startsWith("sdks/")) assert.equal(web.wasm, true, `${path} runs wasm-check in the pull request`);
  }
  // A pull request builds the web wasm only on a cached closure: a change to
  // a crate the web runtime builds on, or a whole-workspace plan, compiles
  // that closure cold (1181 s on pull request 39209102985), so the plan
  // leaves the wasm build, the browser suites and the WASM timer lane to the
  // push and keeps the Web SDK's type and unit tests. A change to the
  // runtime itself, the SDK or the examples builds the wasm in the pull
  // request; a push builds it whenever the lane runs.
  for (const [paths, wasm] of [
    [["crates/meerkat-contracts/src/lib.rs"], false],
    [["crates/meerkat-core/src/lib.rs", "sdks/web/src/runtime.ts"], false],
    [[".github/workflows/ci.yml"], false],
    [["crates/meerkat-web-runtime/src/lib.rs"], true],
    [["sdks/web/src/runtime.ts"], true],
    [["examples/031-wasm-mini-diplomacy-sh/web/tests/regression.test.mjs"], true],
  ]) {
    const plan = planFor(paths, ["--event", "pull_request"]);
    const label = paths.join(" + ");
    assert.equal(plan.example_web, true, `${label} runs the example web lane in the pull request`);
    assert.equal(plan.example_web_wasm, wasm, `${label} ${wasm ? "builds" : "leaves"} the web wasm in the pull request`);
    assert.equal(plan.deferred_to_push.example_web_wasm, !wasm, `${label}: deferred_to_push ${wasm ? "keeps" : "names"} the web wasm`);
    const summary = run(["--format", "github", "--event", "pull_request", "--", ...paths]).stdout;
    assert.equal(
      /^deferred_to_push=.*the web wasm build and browser suites/m.test(summary),
      !wasm,
      `${label}: the gate's deferral notice ${wasm ? "omits" : "names"} the web wasm`,
    );
    assert.match(summary, new RegExp(`^example_web_wasm=${wasm}$`, "m"), `${label}: GitHub output carries example_web_wasm`);
  }
  for (const path of ["crates/meerkat-core/src/lib.rs", "crates/meerkat-rpc/src/lib.rs", "sdks/web/src/runtime.ts"]) {
    assert.equal(planFor([path]).example_web_wasm, true, `a push that changes ${path} builds the web wasm when the lane runs`);
  }
  // wasm-check runs for every crate the wasm build compiles (the web
  // runtime's dependency closure in the cargo graph), the provider crates
  // included (#1108), and for no crate outside it.
  for (const [path, wasm] of [
    ["crates/meerkat-openai/src/lib.rs", true],
    ["crates/meerkat-anthropic/src/lib.rs", true],
    ["crates/meerkat-models/src/lib.rs", true],
    ["crates/meerkat-rest/src/lib.rs", false],
    ["crates/meerkat-rpc/src/lib.rs", false],
    ["crates/meerkat-cli/src/main.rs", false],
  ]) {
    const plan = planFor([path], ["--event", "pull_request"]);
    assert.equal(plan.wasm, wasm, `a pull request that changes ${path} ${wasm ? "runs" : "leaves"} wasm-check`);
    assert.equal(plan.example_web, false, `${path}: the example web suites keep to their own inputs`);
  }
  assert.notEqual(run(["--event", "merge_group", "--", "Cargo.toml"]).status, 0, "an unknown event fails");
}

// Cargo.lock scoping: a lock change that is the only global path plans the
// members whose resolved dependencies it changed, from the head lock's own
// dependency lists; anything it cannot read plans the whole workspace.
if (section()) {
  const lock = (entries, header = "version = 4") =>
    `# This file is automatically @generated by Cargo.\n# It is not intended for manual editing.\n${header}\n\n` +
    entries.map(([name, version, source, dependencies, checksum]) => [
      "[[package]]",
      `name = "${name}"`,
      `version = "${version}"`,
      ...(source ? [`source = "${source}"`] : []),
      ...(checksum ? [`checksum = "${checksum}"`] : []),
      ...(dependencies.length ? ["dependencies = [", ...dependencies.map((dep) => ` "${dep}",`), "]"] : []),
      "",
    ].join("\n")).join("\n");
  const registry = "registry+https://github.com/rust-lang/crates.io-index";
  const members = new Set(["app", "lib-a", "lib-b"]);
  const base = lock([
    ["app", "0.1.0", null, ["lib-a", "lib-b"]],
    ["lib-a", "0.1.0", null, ["leaf 1.0.0", "shared"]],
    ["lib-b", "0.1.0", null, ["shared"]],
    ["leaf", "1.0.0", registry, [], "aa"],
    ["leaf", "2.0.0", registry, [], "bb"],
    ["shared", "1.0.0", registry, ["leaf 2.0.0"], "cc"],
  ]);
  // A version bump of one entry reaches its dependents only.
  const bumped = base.replace('name = "leaf"\nversion = "1.0.0"\nsource = "' + registry + '"\nchecksum = "aa"', 'name = "leaf"\nversion = "1.0.1"\nsource = "' + registry + '"\nchecksum = "ab"')
    .replace('"leaf 1.0.0",', '"leaf 1.0.1",');
  assert.notEqual(bumped, base);
  const bump = lockScope(base, bumped, members);
  assert.deepEqual(bump.members, ["app", "lib-a"], "lib-b does not resolve the bumped leaf");
  assert.ok(bump.removed.includes(`leaf 1.0.0 (${registry})`));
  // A checksum change of a shared entry reaches everything above it.
  const shared = lockScope(base, base.replace('checksum = "cc"', 'checksum = "cd"'), members);
  assert.deepEqual(shared.members, ["app", "lib-a", "lib-b"]);
  // A transitive change walks up through the external graph.
  assert.deepEqual(lockScope(base, base.replace('checksum = "bb"', 'checksum = "bc"'), members).members, ["app", "lib-a", "lib-b"]);
  for (const [label, head, pattern] of [
    ["a header change", lock([], "version = 5"), /header/],
    ["an unchanged entry set", base.replace("\n\n[[package]]", "\n\n\n[[package]]"), /no package entry/],
    ["an unresolvable dependency", base.replace('"shared",\n]', '"missing",\n]'), /names 0 entries/],
    ["an unreadable line", base.replace('checksum = "cc"', "checksum = cc"), /unreadable lock line/],
    ["another table", `${base}\n[[patch.unused]]\nname = "x"\nversion = "1.0.0"\n`, /other than \[\[package\]\]/],
  ]) {
    assert.throws(() => lockScope(base, head, members), pattern, `${label} is refused`);
  }
  assert.equal(parseCargoLock(readFileSync(resolve(root, "Cargo.lock"), "utf8")).entries.size > 100, true, "the real lock parses");
  // End to end: a base lock whose machine-dsl-tests-only entry differs
  // plans that one member, not the workspace.
  const real = readFileSync(resolve(root, "Cargo.lock"), "utf8");
  const trybuild = /\[\[package\]\]\nname = "trybuild"\nversion = "[^"]+"\nsource = "[^"]+"\nchecksum = "([0-9a-f]+)"/.exec(real);
  assert.ok(trybuild, "the lock holds trybuild");
  const dir = mkdtempSync(join(tmpdir(), "ci-lanes-lock-"));
  try {
    const baseLock = join(dir, "Cargo.lock.base");
    writeFileSync(baseLock, real.replace(`checksum = "${trybuild[1]}"`, `checksum = "${"0".repeat(64)}"`));
    for (const event of ["push", "pull_request"]) {
      const plan = planFor(["Cargo.lock"], ["--event", event, "--base-lock", baseLock]);
      assert.equal(plan.mode, "packages", `${event}: a scoped lock change is not the workspace`);
      assert.deepEqual(plan.packages, ["machine-dsl-tests"], `${event}: only trybuild's dependent`);
      assert.deepEqual(plan.lock_scope.members, ["machine-dsl-tests"]);
      assert.match(plan.reason, /resolve a changed Cargo\.lock entry/);
      assert.equal(plan.bazel_graph, true, "the lock still runs the Bazel graph check");
      assertLanes(plan, `scoped lock (${event})`);
    }
    // Another global path beside the lock, or no base lock, plans the
    // workspace.
    assert.equal(planFor(["Cargo.lock", "Cargo.toml"], ["--base-lock", baseLock]).mode, "workspace");
    const unscoped = planFor(["Cargo.lock"]);
    assert.equal(unscoped.mode, "workspace");
    assert.match(unscoped.reason, /not scoped: no base lock/);
    writeFileSync(baseLock, real.replace("version = 4", "version = 3"));
    const header = planFor(["Cargo.lock"], ["--base-lock", baseLock]);
    assert.equal(header.mode, "workspace", "a lock format change plans the workspace");
    assert.match(header.lock_scope.error, /header/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

// A path list is never a release projection: only a --base/--head diff with
// verified evidence is (scripts/ci-release-projection-selftest.mjs).
if (section()) {
  const plan = planFor(["Cargo.toml", "Cargo.lock", "CHANGELOG.md", "README.md"]);
  assert.equal(plan.release_projection, null, "a release-shaped path list keeps the ordinary plan");
  assert.equal(plan.mode, "workspace");
  assertLanes(plan, "release-shaped path list");
}

// Machine-authority-only: TLA+ models and machine specs are not Cargo
// inputs, but the governance flag must fire so machine-check-drift runs.
if (section()) {
  const plan = planFor(["specs/machines/meerkat_machine/model.tla", "specs/compositions/meerkat_mob_seam/ci.cfg"]);
  assert.equal(plan.rust_changed, false);
  assert.equal(plan.mode, "none");
  assert.equal(plan.machine_authority, true);
  assert.deepEqual(plan.shards, []);
}

// Poster-only: the poster gate runs, but the change is not machine
// authority, so it cannot start the machine-authority lanes (TLC).
if (section()) {
  const plan = planFor(["docs/internal/machine-posters/mob_machine.html", "scripts/machine-posters/generate-machine-posters.mjs"]);
  assert.equal(plan.rust_changed, false);
  assert.equal(plan.machine_authority, false);
  assert.equal(plan.machine_posters, true);
}

// The typed governance gates run on the agent gate's governance paths: the
// machine-authority paths and the dogma documents (scripts/buildbuddy-agent-gate,
// is_governance_path).
if (section()) {
  assert.equal(planFor(["specs/machines/meerkat_machine/model.tla"]).governance_gates, true, "machine authority runs the governance gates");
  for (const path of [
    ".claude/skills/meerkat-dogma-inquisition/SKILL.md",
    "docs/architecture/meerkat-dogma.md",
    "docs/architecture/meerkat-dogma-commentary.md",
    "docs/internal/dogma-audits/PR759-final-ledger.md",
  ]) {
    const plan = planFor([path]);
    assert.equal(plan.governance_gates, true, `${path} runs the governance gates`);
    assert.equal(plan.machine_authority, false, `${path} is not machine authority`);
  }
  for (const path of ["docs/architecture/meerkat-dogma-notes.md", ".claude/skills/meerkat-architecture/SKILL.md", "docs/internal/machine-posters/mob_machine.html"]) {
    assert.equal(planFor([path]).governance_gates, false, `${path} does not run the governance gates`);
  }
  const gate = readFileSync(resolve(root, "scripts/buildbuddy-agent-gate"), "utf8");
  const start = gate.indexOf("is_governance_path() {");
  assert.ok(start >= 0, "scripts/buildbuddy-agent-gate defines is_governance_path");
  const body = gate.slice(start, gate.indexOf("\n}\n", start));
  assert.ok(body.includes("scripts/machine-authority-changed"), "the agent gate's governance paths start from machine authority");
  const patterns = body
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => /^[^#(]\S*\)$/.test(line))
    .flatMap((line) => line.slice(0, -1).split("|"));
  assert.deepEqual(patterns, GOVERNANCE_DOC_PATTERNS, "the classifier's governance documents are the agent gate's");
}

// A generated machine kernel is both machine authority and a Rust source
// owned by meerkat-machine-kernels.
if (section()) {
  const plan = planFor(["crates/meerkat-machine-kernels/src/generated/meerkat.rs"]);
  assert.equal(plan.mode, "packages");
  assert.deepEqual(plan.packages, ["meerkat-machine-kernels"]);
  assert.equal(plan.machine_authority, true);
  assertLanes(plan, "generated kernel");
}

// A Rust source outside every workspace package cannot be attributed, so it
// fails closed into the workspace instead of into nothing.
if (section()) {
  const plan = planFor(["examples/001-hello-meerkat-rs/main.rs"]);
  assert.equal(plan.mode, "workspace");
  assert.deepEqual(plan.unmapped_rust_paths, ["examples/001-hello-meerkat-rs/main.rs"]);
  assertLanes(plan, "unmapped .rs");
}

// A crate manifest selects its crate (and the closure through dependents).
if (section()) {
  const plan = planFor(["crates/meerkat-openai/Cargo.toml", "crates/meerkat/src/help.rs"]);
  assert.equal(plan.mode, "packages");
  assert.deepEqual(plan.packages, ["meerkat", "meerkat-openai"]);
  assertLanes(plan, "manifest + facade");
  assert.ok(plan.closure.includes("meerkat-mob"));
  assert.equal(plan.shards.length, 2, "one shard per changed package below the shard cap");
}

// Many changed packages are packed into the shard cap, never dropped.
if (section()) {
  const paths = [
    "crates/meerkat-core/src/lib.rs",
    "crates/meerkat-runtime/src/lib.rs",
    "crates/meerkat-mob/src/lib.rs",
    "crates/meerkat-rpc/src/lib.rs",
    "crates/meerkat-rest/src/lib.rs",
    "crates/meerkat-cli/src/main.rs",
    "crates/meerkat-session/src/lib.rs",
    "crates/meerkat-store/src/lib.rs",
    "crates/xtask/src/main.rs",
  ];
  const plan = planFor(paths, ["--max-shards", "4"]);
  assert.equal(plan.mode, "packages");
  assert.equal(plan.packages.length, 9);
  assert.equal(plan.shards.length, 4);
  assertLanes(plan, "nine packages in four shards");
}

// A pull request that changes crates/xtask runs xtask's unit lane and its
// machine-authority feature suite (main went red through #1362 because both
// were deferred).
if (section()) {
  const plan = planFor(["crates/xtask/src/machines.rs"]);
  assert.deepEqual(plan.unit_deferred, [], "xtask is not deferred to main");
  assert.deepEqual(unitOf(plan).shards.map((shard) => shard.packages), [["xtask"]]);
  assert.ok(
    unitOf(plan).suites.some((suite) => suite.packages[0] === "xtask" && suite.features.includes("machine-authority")),
    "the xtask machine-authority suite runs in the pull request",
  );
  for (const shard of [...unitOf(plan).shards, ...unitOf(plan).suites]) {
    assert.ok(shard.estimated_minutes <= plan.pr_unit_budget_minutes, `${shard.name} fits the pull-request budget`);
  }
  // Its tests run 5-7 minutes on a hosted runner, so it never shares its
  // lane: another changed package packs apart from it.
  const mixed = planFor(["crates/xtask/src/machines.rs", "crates/meerkat-core/src/lib.rs", "crates/meerkat-tools/src/lib.rs"]);
  assert.deepEqual(
    unitOf(mixed).shards.filter((shard) => shard.packages.includes("xtask")).map((shard) => shard.packages),
    [["xtask"]],
    "xtask's unit lane holds xtask alone",
  );
  assert.deepEqual(
    unitOf(mixed).shards.flatMap((shard) => shard.packages).sort(),
    ["meerkat-core", "meerkat-tools", "xtask"],
    "and every changed package still has a unit lane",
  );
}

// Embedded inputs the facade compiles in through include macros select the
// facade even though they are Markdown outside its directory.
if (section()) {
  const plan = planFor([".claude/skills/meerkat-platform/SKILL.md"]);
  assert.equal(plan.mode, "packages");
  assert.deepEqual(plan.packages, ["meerkat"]);
  assertLanes(plan, "embedded skill doc");
}

// A crate can link a file of another crate into its own directory, such as a
// test fixture both crates' tests read. Git records the link, not the file
// it names, so the planner resolves the link: a change to that file selects
// the linking crate as well as the file's own crate, and a pull request runs
// the linking crate's unit lane. The row adds such a link (staged, not
// committed) in a scratch worktree of HEAD and plans there with this
// checkout's classifier. Its caches stay in the scratch directory
// (XDG_CACHE_HOME), and repo-cargo takes this checkout's Cargo home and lane
// name, so cargo metadata there downloads nothing and leaves no lane behind.
if (section()) {
  const scratch = mkdtempSync(join(tmpdir(), "ci-lanes-cross-crate-link-"));
  // A unique name: concurrent runs share the repository's worktree list.
  const tree = join(scratch, basename(scratch));
  const git = (args, cwd) => {
    const result = spawnSync("git", args, { cwd, encoding: "utf8" });
    assert.equal(result.status, 0, `git ${args.join(" ")}: ${result.stderr}`);
  };
  const printed = spawnSync(join(root, "scripts/repo-cargo"), ["--print-env"], { cwd: root, encoding: "utf8" });
  assert.equal(printed.status, 0, `repo-cargo --print-env: ${printed.stderr}`);
  const cargo = Object.fromEntries(
    printed.stdout.split("\n").filter((line) => line.includes("=")).map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]),
  );
  assert.ok(cargo.CARGO_HOME && cargo.lane_key, "repo-cargo names its Cargo home and lane");
  const env = { ...process.env, XDG_CACHE_HOME: join(scratch, "cache"), CARGO_HOME: cargo.CARGO_HOME, RUST_LANE_ID: cargo.lane_key };
  const target = "crates/meerkat-core/tests/fixtures/v0_8_8_manifest.json";
  const sibling = "crates/meerkat-core/tests/fixtures/v0_8_8_slim_session.json";
  const link = "crates/meerkat-runtime/tests/fixtures/cross_crate_link_selftest.json";
  let added = false;
  try {
    git(["worktree", "add", "--quiet", "--detach", tree, "HEAD"], root);
    added = true;
    for (const path of [target, sibling]) assert.ok(existsSync(join(tree, path)), `${path} exists at HEAD`);
    assert.ok(!existsSync(join(tree, link)), `${link} is free at HEAD`);
    mkdirSync(dirname(join(tree, link)), { recursive: true });
    symlinkSync(relative(dirname(join(tree, link)), join(tree, target)), join(tree, link));
    git(["add", "--", link], tree);
    const planIn = (path) => {
      const result = spawnSync("node", [classifier, "--format", "json", "--event", "pull_request", "--", path], {
        cwd: tree,
        encoding: "utf8",
        env,
        maxBuffer: 64 * 1024 * 1024,
      });
      assert.equal(result.status, 0, `classifier failed in the scratch worktree: ${result.stderr}`);
      return JSON.parse(result.stdout);
    };
    const linked = planIn(target);
    assert.deepEqual(linked.packages, ["meerkat-core", "meerkat-runtime"], "a linked fixture selects its own crate and the linking crate");
    assert.ok(linked.unit_packages.includes("meerkat-runtime"), "the linking crate's unit lane runs in the pull request");
    assertLanes(linked, "a fixture another crate links");
    assert.deepEqual(planIn(sibling).packages, ["meerkat-core"], "a fixture no link names selects its own crate alone");
    assert.deepEqual(planIn(link).packages, ["meerkat-runtime"], "the link itself selects the crate that holds it");
  } finally {
    if (added) spawnSync("git", ["worktree", "remove", "--force", tree], { cwd: root });
    rmSync(scratch, { recursive: true, force: true });
  }
}

// Release candidates: with --candidate-only (ci.yml's change classification
// passes it) a pull request that changes neither the version stamp nor the
// candidate declaration is planned as a change of nothing, whatever it
// changes, so only the jobs that run on every event run and the CI gate
// reports. A candidate's pull request, every push and an unknown diff are
// planned as without the flag.
if (section()) {
  const source = "crates/meerkat-core/src/lib.rs";
  const candidateArgs = ["--event", "pull_request", "--candidate-only"];
  const ordinary = planFor([source, "Cargo.toml", ".github/workflows/ci.yml"], candidateArgs);
  assert.equal(ordinary.candidate, false, "a pull request without a candidate file is no candidate");
  assert.equal(ordinary.mode, "none");
  assert.equal(ordinary.rust_changed, false);
  assert.equal(
    ordinary.reason,
    "not a release candidate: 3 changed path(s), none of them artifacts/schemas/version.json or ci/release-candidate; no lane runs",
  );
  assert.deepEqual(ordinary.changed_paths, [], "no path of an ordinary pull request is planned");
  assert.deepEqual(ordinary.packages, []);
  assert.deepEqual(ordinary.shards, []);
  for (const flag of [
    "generated_contract",
    "machine_authority",
    "machine_posters",
    "governance_gates",
    "wasm",
    "sdk_host",
    "bazel_graph",
    "examples_browser",
    "example_web",
    "example_web_wasm",
    "docs_only",
  ]) {
    assert.equal(ordinary[flag], false, `an ordinary pull request sets no ${flag}`);
  }
  // The GitHub outputs the lanes' job conditions read select nothing.
  const outputs = run(["--format", "github", ...candidateArgs, "--", source, "Cargo.toml"]);
  assert.equal(outputs.status, 0, outputs.stderr);
  const scalar = (name) =>
    outputs.stdout
      .split("\n")
      .find((line) => line.startsWith(`${name}=`))
      ?.slice(name.length + 1);
  assert.equal(scalar("rust_changed"), "false");
  assert.equal(scalar("mode"), "none");
  for (const count of [
    "shard_count",
    "unit_shard_count",
    "integration_count",
    "closure_test_count",
    "feature_check_count",
    "floor_check_count",
  ]) {
    assert.equal(scalar(count), "0", `an ordinary pull request plans no ${count}`);
  }
  for (const flag of [
    "closure_check",
    "rustdoc",
    "governed_jsonl",
    "mcp_confinement_positive",
    "connect_checks",
    "governance_gates",
    "machine_authority",
    "generated_contract",
    "bazel_graph",
    "wasm",
  ]) {
    assert.equal(scalar(flag), "false", `an ordinary pull request runs no ${flag}`);
  }
  // Warnings read the original diff while the build plan stays empty.
  const none = { sdk: false, decorators: false, posters: false };
  for (const [path, selected] of [
    ["meta/installer/release/forge-release-inputs.json", {}],
    ["tools/sdk-codegen/generate.py", { sdk: true }],
    ["crates/meerkat-runtime/src/store/mod.rs", { decorators: true }],
    ["crates/meerkat-mob-mcp/Cargo.toml", { decorators: true }],
    ["meta/crates/meerkat-meta/src/console_voice/body_read_counting_store.rs", { decorators: true }],
    ["specs/machines/mob_machine/model.tla", { posters: true }],
    ["docs/internal/machine-posters/deleted.html", { posters: true }],
  ]) {
    const plan = planFor([path], candidateArgs);
    assert.deepEqual(plan.pr_warnings, { ...none, ...selected }, path);
    assert.equal(plan.mode, "none");
    assert.equal(plan.machine_authority || plan.machine_posters || plan.generated_contract, false);
  }
  const warnings = run(["--format", "github", ...candidateArgs, "--",
    "crates/meerkat-mob-mcp/src/agent_tools.rs",
    "crates/meerkat-runtime/src/store/mod.rs",
    "scripts/machine-posters/generate-machine-posters.mjs",
  ]);
  assert.equal(warnings.status, 0, warnings.stderr);
  for (const key of Object.keys(none)) {
    assert.match(warnings.stdout, new RegExp(`^warn_${key}=true$`, "m"));
  }
  // Each candidate file makes the pull request a candidate, planned as
  // without the flag.
  for (const path of RELEASE_CANDIDATE_PATHS) {
    const candidate = planFor([source, path], candidateArgs);
    const plain = planFor([source, path], ["--event", "pull_request"]);
    assert.equal(candidate.pr_warnings, null);
    assert.equal(candidate.candidate, true, `${path} declares a candidate`);
    assert.equal(plain.candidate, null, "without the flag no pull request is judged");
    assert.deepEqual({ ...candidate, candidate: null }, plain, `${path}: a candidate's pull request is planned as without the flag`);
    assertLanes(candidate, `candidate pull request (${path})`);
  }
  const marker = ["ci/release-candidate"];
  assert.equal(planFor(marker, ["--event", "push", "--candidate-only"]).generated_contract, true);
  assert.equal(planFor(marker, candidateArgs).generated_contract, false);
  // A push is never held back, and neither is a pull request whose diff is
  // unknown.
  const push = planFor([source], ["--event", "push", "--candidate-only"]);
  assert.equal(push.candidate, null);
  assert.equal(push.pr_warnings, null);
  assert.deepEqual(push, planFor([source], ["--event", "push"]), "a push is planned as without the flag");
  const unknown = run(["--format", "json", ...candidateArgs]);
  assert.equal(unknown.status, 0, unknown.stderr);
  assert.equal(JSON.parse(unknown.stdout).pr_warnings, null);
  assert.equal(JSON.parse(unknown.stdout).mode, "workspace", "an unknown diff plans the whole workspace");
}

// Generated-contract and SDK-host flags.
if (section()) {
  const plan = planFor(["artifacts/schemas/version.json", "sdks/python/meerkat/client.py"]);
  assert.equal(plan.generated_contract, true);
  assert.equal(plan.sdk_host, true);
}

// No diff base at all: the plan is the whole workspace, never nothing.
if (section()) {
  const result = run(["--format", "json"]);
  assert.equal(result.status, 0, result.stderr);
  const plan = JSON.parse(result.stdout);
  assert.equal(plan.mode, "workspace");
  assertLanes(plan, "no base");
}
if (section()) {
  const result = run(["--format", "json", "--base", "0000000000000000000000000000000000000000"]);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(JSON.parse(result.stdout).mode, "workspace");
}
if (section()) {
  const result = run(["--format", "json", "--base", "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef", "--head", "HEAD"]);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(JSON.parse(result.stdout).mode, "workspace", "unknown base escalates to the workspace");
}

// GitHub output: every key the workflow reads, and a well-formed matrix.
if (section()) {
  const result = run(["--format", "github", "--", "crates/meerkat-core/src/lib.rs"]);
  assert.equal(result.status, 0, result.stderr);
  const lines = Object.fromEntries(
    result.stdout.trim().split("\n").map((line) => {
      const index = line.indexOf("=");
      return [line.slice(0, index), line.slice(index + 1)];
    }),
  );
  for (const key of [
    "event",
    "rust_changed",
    "mode",
    "reason",
    "generated_contract",
    "machine_authority",
    "machine_posters",
    "governance_gates",
    "wasm",
    "sdk_host",
    "bazel_graph",
    "examples_browser",
    "example_web",
    "docs_only",
    "package_count",
    "closure_count",
    "closure_flags",
    "closure_check",
    "closure_check_count",
    "closure_check_matrix",
    "rustdoc",
    "governed_jsonl",
    "mcp_confinement_positive",
    "guard_lane_reasons",
    "deferred_to_push",
    "shard_count",
    "shard_matrix",
  ]) {
    assert.ok(key in lines, `github output has ${key}`);
  }
  assert.equal(lines.rust_changed, "true");
  assert.deepEqual(bothWaves(lines, "shard_matrix", "shard_rest_matrix"), [{ name: "core", packages: "-p meerkat-core", targets: "--all-targets" }]);
  assert.match(lines.closure_flags, /-p meerkat-core/);
  // The closure check runs one job per product's part of the closure, Core's
  // first: each row checks exactly one part of closure_flags with every
  // feature. After a Core change each product's part gets a second job that
  // checks it with its default features: --all-features never compiles the
  // code a product builds only without one of its features.
  const closureParts = JSON.parse(lines.closure_check_matrix).include;
  const allFeatureParts = closureParts.filter((row) => row.features === "all");
  assert.deepEqual(allFeatureParts.map((row) => row.packages), lines.closure_flags.split(" ; "), "one closure-check job per product's part");
  assert.equal(closureParts[0].product, CORE, "Core's part comes first");
  assert.equal(new Set(allFeatureParts.map((row) => row.product)).size, allFeatureParts.length, "a product's part is one job");
  for (const row of closureParts) {
    const count = row.packages.split(" ").filter((word) => word === "-p").length;
    const features = row.features === "default" ? ", default features" : "";
    assert.equal(row.name, `${row.product}, ${count} crates${features}`, `${row.name} names its product, its crate count and its features`);
    // A Core change checks every target of the products' parts.
    assert.equal(row.targets, row.product === CORE ? "lib" : "all", `${row.name} checks the targets its part needs`);
  }
  assert.deepEqual(
    closureParts.filter((row) => row.features === "default").map((row) => [row.product, row.packages]),
    allFeatureParts.filter((row) => row.product !== CORE).map((row) => [row.product, row.packages]),
    "after a Core change each product's part is checked with its default features too",
  );
  assert.equal(Number(lines.closure_check_count), closureParts.length);
  assert.equal(
    allFeatureParts.reduce((sum, row) => sum + row.packages.split(" ").filter((word) => word === "-p").length, 0),
    Number(lines.closure_count),
    "the parts together check the whole closure",
  );
  for (const key of ["unit_shard_count", "unit_shard_matrix", "unit_deferred", "unit_deferred_count", "unit_rows_on_main", "unit_rows_on_main_count", "main_unit_shard_count", "main_unit_shard_matrix"]) {
    assert.ok(key in lines, `github output has ${key}`);
  }
  // Core's unit row runs on main on a push (and in the unit lane of a pull
  // request, below).
  assert.equal(lines.unit_shard_count, "0");
  assert.equal(lines.unit_rows_on_main, "core");
  assert.ok(bothWaves(lines, "main_unit_shard_matrix", "main_unit_rest_shard_matrix").some((row) => row.packages === testRowFlags("-p meerkat-core")));
  const prLines = Object.fromEntries(
    run(["--format", "github", "--event", "pull_request", "--", "crates/meerkat-core/src/lib.rs"]).stdout.trim().split("\n")
      .map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]),
  );
  assert.equal(prLines.unit_shard_count, "1");
  assert.equal(prLines.unit_rows_on_main_count, "0");
  assert.deepEqual(
    JSON.parse(prLines.unit_shard_matrix).include.map((row) => row.packages).sort(),
    [testRowFlags("-p meerkat-core")],
  );
  assert.equal(lines.unit_deferred, "");
  assert.ok(Number(lines.main_unit_shard_count) >= 2);
  const integrationRows = JSON.parse(lines.integration_matrix).include;
  assert.deepEqual(integrationRows.find((row) => row.name === "standalone-turn-lifecycle"), {
    name: "standalone-turn-lifecycle",
    packages: testRowFlags("-p meerkat"),
    tests: "--test standalone_turn_lifecycle",
  });
  assert.deepEqual(integrationRows.find((row) => row.name === "rpc-configured-turn-limit"), {
    name: "rpc-configured-turn-limit",
    packages: testRowFlags("-p meerkat-rpc"),
    tests: "--test configured_turn_limit",
  });
}
if (section()) {
  const result = run(["--format", "github", "--", "crates/meerkat-mob/src/lib.rs"]);
  const lines = Object.fromEntries(result.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  assert.equal(lines.unit_shard_count, "0");
  assert.equal(lines.unit_deferred, "meerkat-mob");
  assert.deepEqual(JSON.parse(lines.unit_shard_matrix).include, [{ name: "none", packages: "" }]);
  assert.equal(lines.shard_count, "1");
}
if (section()) {
  const result = run(["--format", "github", "--", "docs/index.mdx"]);
  const lines = Object.fromEntries(result.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  assert.deepEqual(JSON.parse(lines.shard_matrix).include, [{ name: "none", packages: "" }]);
  assert.equal(lines.rust_changed, "false");
  // A docs-only push to main has no unit lanes: the main-unit matrix is
  // empty (no "none" shard for the job to trip over) and its count is 0.
  assert.deepEqual(JSON.parse(lines.main_unit_shard_matrix), { include: [] });
  assert.equal(lines.main_unit_shard_count, "0");
  assert.equal(lines.unit_shard_count, "0");
  assert.equal(lines.unit_deferred, "");
}
if (section()) {
  const plan = planFor(["CHANGELOG.md"]);
  assert.equal(plan.rust_changed, false);
  assert.deepEqual(plan.main_unit_shards, [], "a CHANGELOG-only merge yields no main unit lanes");
  assert.deepEqual(plan.main_archive_builds, [], "a CHANGELOG-only merge yields no archived lanes");
  assert.deepEqual(plan.main_archive_runs, []);
}

// A push runs the unit lane's rows on main, verbatim, and the two jobs run
// a row with the same steps.
if (section()) {
  for (const [label, paths] of [
    ["workspace push", ["Cargo.toml"]],
    ["core push", ["crates/meerkat-core/src/lib.rs"]],
    ["facade push", ["crates/meerkat/src/experimental_gpt_live.rs"]],
    ["session push", ["crates/meerkat-session/src/lib.rs"]],
    ["xtask push", ["crates/xtask/src/main.rs"]],
  ]) {
    const push = assertUnitRowsOnMain(paths, label);
    assert.ok(push.unit_rows_on_main.length > 0, `${label}: the push runs unit rows on main`);
  }
  // A change to the mob chain alone has no unit rows: its packages are
  // deferred to main, as before.
  const chain = assertUnitRowsOnMain(["crates/meerkat-rpc/src/lib.rs"], "rpc push");
  assert.deepEqual(chain.unit_rows_on_main, [], "a mob-chain change has no unit rows");
  assert.deepEqual(chain.unit_deferred, ["meerkat-rpc"]);
  const github = run(["--format", "github", "--event", "push", "--", "crates/meerkat-core/src/lib.rs"]);
  assert.equal(github.status, 0, github.stderr);
  const lines = Object.fromEntries(github.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  assert.equal(lines.unit_shard_count, "0", "a push's unit lane runs no row");
  assert.equal(lines.unit_rows_on_main, "core");
  assert.equal(lines.unit_rows_on_main_count, "1");
  assert.ok(bothWaves(lines, "main_unit_shard_matrix", "main_unit_rest_shard_matrix").some((row) => row.name === "core" && row.packages === testRowFlags("-p meerkat-core")));
  assertUnitJobsMatch(readFileSync(resolve(root, ".github/workflows/ci.yml"), "utf8"), "ci.yml");
}

// Long rows first: each two-wave lane's rows split by their measured
// duration (ROW_DURATIONS, or --row-durations): rows at WAVE_FIRST_SECONDS
// or more, and rows never measured, start first; a main unit row may carry
// a unit row's measurement; every row is in exactly one wave; and the
// GitHub outputs split each lane's matrix and count the same way.
if (section()) {
  const scratch = mkdtempSync(join(tmpdir(), "ci-lanes-waves-"));
  try {
    const table = (rows, extra = {}) => {
      const file = join(scratch, `table-${Object.keys(rows).length}-${Math.random().toString(36).slice(2)}.json`);
      writeFileSync(file, JSON.stringify({ schema_version: 2, rows, ...extra }));
      return file;
    };
    const wavesFor = (rows, paths = ["crates/meerkat-core/src/lib.rs"]) => planFor(paths, ["--event", "push", "--row-durations", table(rows)]).waves;
    const below = WAVE_FIRST_SECONDS - 1;
    let waves = wavesFor({ "clippy:core": below, "main-unit:core": WAVE_FIRST_SECONDS });
    assert.deepEqual(waves.clippy, { first: [], rest: ["core"] }, "a short Clippy row waits");
    assert.ok(waves.main_unit.first.includes("core"), "a row measured at the threshold starts first");
    waves = wavesFor({ "unit:core": below });
    assert.ok(waves.main_unit.rest.includes("core"), "a main unit row carries its unit row's measurement");
    assert.ok(!waves.main_unit.first.includes("core"));
    waves = wavesFor({ "main-unit:core": WAVE_FIRST_SECONDS, "unit:core": below });
    assert.ok(waves.main_unit.first.includes("core"), "its own measurement comes before the unit row's");
    // Rows never measured start first: an empty table plans every row first.
    const workspace = planFor(["Cargo.toml"], ["--event", "push", "--row-durations", table({})]);
    for (const [lane, rows] of [
      ["clippy", workspace.shards],
      ["main_unit", [...workspace.main_unit_shards, ...workspace.main_feature_unit_shards]],
      ["closure_tests", workspace.closure_test_rows],
      ["feature_check", workspace.feature_check_jobs],
    ]) {
      assert.deepEqual(workspace.waves[lane], { first: rows.map((row) => row.name), rest: [] }, `${lane}: an unmeasured row starts first`);
    }
    // The real table splits a whole-workspace push into both waves, each row in one.
    const real = planFor(["Cargo.toml"], ["--event", "push"]);
    for (const [lane, rows] of [
      ["clippy", real.shards],
      ["main_unit", [...real.main_unit_shards, ...real.main_feature_unit_shards]],
      ["closure_tests", real.closure_test_rows],
      ["feature_check", real.feature_check_jobs],
    ]) {
      const { first, rest } = real.waves[lane];
      assert.ok(first.length > 0 && rest.length > 0, `${lane}: the measured table splits a workspace push`);
      assert.deepEqual([...first, ...rest].sort(), rows.map((row) => row.name).sort(), `${lane}: every row is in exactly one wave`);
    }
    // A repack keeps a row's measurement. Packing is by Rust line count, so
    // a merge can change a packed row's member count ("core+12" becoming
    // "core+13"); the table measures the row under its anchor, and the plan's
    // packed rows land by that measurement, whatever count the tree gives
    // them.
    assert.deepEqual(
      ["core+12", "openai+8 bazel set", "rkat+5 matrix", "tests meerkat 1/5+3", "integration-tests+1", "mob 1/2", "mob[openai-live] 1/2", "meerkat", "e2e-fast"].map(rowKey),
      ["core", "openai bazel set", "rkat matrix", "tests meerkat 1/5", "integration-tests", "mob 1/2", "mob[openai-live] 1/2", "meerkat", "e2e-fast"],
      "a row's key drops only the member count after its anchor",
    );
    // Two rows of a lane never share a key (their bins have disjoint
    // members); a plan in which they did is an internal error, not two rows
    // sharing one measurement.
    assert.throws(
      () => waveOf("clippy", [{ name: "core+1" }, { name: "core+2" }], {}),
      /internal error: clippy rows "core\+1" and "core\+2" share the measurement key "core"/,
    );
    // A packed main unit row carries its unit row's measurement by key too.
    assert.deepEqual(
      waveOf("main-unit", [{ name: "core+3" }], { "unit:core": below }),
      { first: [], rest: ["core+3"] },
      "a packed main unit row falls back to its unit row's measurement under its key",
    );
    // Every row of the four lanes (and the unit lane) of a whole-workspace
    // push and pull request has a key that is its own key, and the reader
    // accepts a table of those keys: the generator's output is the reader's
    // form.
    const keyed = {};
    for (const event of ["push", "pull_request"]) {
      const plan = planFor(["Cargo.toml"], ["--event", event, "--row-durations", table({})]);
      for (const [lane, rows] of [
        ["clippy", plan.shards],
        ["unit", [...plan.unit_shards, ...plan.unit_feature_shards]],
        ["main-unit", [...plan.main_unit_shards, ...plan.main_feature_unit_shards]],
        ["closure-tests", plan.closure_test_rows],
        ["feature-check", plan.feature_check_jobs],
      ]) {
        for (const { name } of rows) {
          assert.equal(rowKey(rowKey(name)), rowKey(name), `${event}: ${lane} row ${name} has a fixed key`);
          keyed[`${lane}:${rowKey(name)}`] = 1;
        }
      }
    }
    assert.ok(Object.keys(keyed).length > 0);
    assert.deepEqual(readRowDurations(table(keyed)), keyed, "the reader accepts every row's key");
    const unmeasured = planFor(["Cargo.toml"], ["--event", "push", "--row-durations", table({})]);
    const anchors = {};
    const packed = {};
    for (const [lane, key, rows] of [
      ["clippy", "clippy", unmeasured.shards],
      ["main_unit", "main-unit", [...unmeasured.main_unit_shards, ...unmeasured.main_feature_unit_shards]],
      ["closure_tests", "closure-tests", unmeasured.closure_test_rows],
      ["feature_check", "feature-check", unmeasured.feature_check_jobs],
    ]) {
      packed[lane] = rows.map((row) => row.name).filter((name) => rowKey(name) !== name);
      assert.ok(packed[lane].length > 0, `${lane}: a workspace push packs rows`);
      for (const name of packed[lane]) anchors[`${key}:${rowKey(name)}`] = below;
    }
    const measured = planFor(["Cargo.toml"], ["--event", "push", "--row-durations", table(anchors)]).waves;
    for (const [lane, names] of Object.entries(packed)) {
      assert.deepEqual(names.filter((name) => !measured[lane].rest.includes(name)), [], `${lane}: a packed row is measured under its anchor`);
    }
    const github = run(["--format", "github", "--event", "push", "--", "Cargo.toml"]);
    assert.equal(github.status, 0, github.stderr);
    const lines = Object.fromEntries(github.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
    const names = (key) => JSON.parse(lines[key]).include.map((row) => row.name).filter((name) => name !== "none");
    for (const [lane, first, rest, firstCount, restCount, total] of [
      ["clippy", "shard_matrix", "shard_rest_matrix", "shard_first_count", "shard_rest_count", "shard_count"],
      ["main_unit", "main_unit_shard_matrix", "main_unit_rest_shard_matrix", "main_unit_first_count", "main_unit_rest_count", "main_unit_shard_count"],
      ["closure_tests", "closure_test_matrix", "closure_test_rest_matrix", "closure_test_first_count", "closure_test_rest_count", "closure_test_count"],
      ["feature_check", "feature_check_matrix", "feature_check_rest_matrix", "feature_check_first_count", "feature_check_rest_count", "feature_check_count"],
    ]) {
      assert.deepEqual(names(first), real.waves[lane].first, `${lane}: the first-wave matrix holds the first wave`);
      assert.deepEqual(names(rest), real.waves[lane].rest, `${lane}: the rest matrix holds the rest`);
      assert.equal(Number(lines[firstCount]), real.waves[lane].first.length, `${lane}: first count`);
      assert.equal(Number(lines[restCount]), real.waves[lane].rest.length, `${lane}: rest count`);
      assert.equal(Number(lines[total]), real.waves[lane].first.length + real.waves[lane].rest.length, `${lane}: the count is the lane's whole`);
    }
    // A table the planner cannot read stops the plan: schema 1 keyed rows by
    // their full names, and a key that still carries a member count can
    // never match a row.
    for (const [label, file] of [
      ["the previous schema", table({ "clippy:core": 600 }, { schema_version: 1 })],
      ["a member count", table({ "clippy:core+12": 600 })],
      ["an unknown lane", table({ "integration:core": 600 })],
      ["zero seconds", table({ "clippy:core": 0 })],
      ["fractional seconds", table({ "clippy:core": 600.5 })],
      ["seconds as text", table({ "clippy:core": "600" })],
    ]) {
      const result = run(["--format", "json", "--row-durations", file, "--", "crates/meerkat-core/src/lib.rs"]);
      assert.equal(result.status, 1, `${label}: the plan stops`);
    }
    // The table's generator: a row is its lane and its matrix name's key, and
    // keeps the longest successful job, across packings of one anchor too.
    assert.equal(rowOf("Clippy (mob)"), "clippy:mob");
    assert.equal(rowOf("Main unit tests (meerkat[openai-live])"), "main-unit:meerkat[openai-live]");
    assert.equal(rowOf("Closure tests (tests mob 1/4+3)"), "closure-tests:tests mob 1/4");
    assert.equal(rowOf("Feature combinations (mob+4 bazel set)"), "feature-check:mob bazel set");
    assert.equal(rowOf("Unit tests (core+4)"), "unit:core");
    assert.equal(rowOf("CI gate"), null);
    assert.equal(rowOf("Integration tests (runtime)"), null);
    const job = (name, conclusion, seconds) => ({ name, conclusion, started_at: "2026-01-01T00:00:00Z", completed_at: new Date(Date.parse("2026-01-01T00:00:00Z") + seconds * 1000).toISOString() });
    assert.deepEqual(
      durationsOf([job("Clippy (mob)", "success", 600), job("Clippy (mob)", "success", 700), job("Clippy (mob)", "failure", 900), job("Clippy (rpc)", "cancelled", 800), job("CI gate", "success", 30)]),
      { "clippy:mob": 700 },
      "the longest successful job of each row",
    );
    assert.deepEqual(
      durationsOf([job("Clippy (core+12)", "success", 300), job("Clippy (core+13)", "success", 400)]),
      { "clippy:core": 400 },
      "two packings of one anchor share its row",
    );
    // The checked-in table is readable and measures only the planned lanes.
    const durations = readRowDurations(resolve(root, ROW_DURATIONS));
    assert.ok(Object.keys(durations).length > 0, "the checked-in table measures rows");
    for (const key of Object.keys(durations)) {
      assert.ok(["unit", ...WAVE_LANES].includes(key.slice(0, key.indexOf(":"))), `${key} names a measured lane`);
    }
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

// Every unit-lane row names the targets its packages have: Cargo refuses
// --lib for a run whose packages have no library (rkat and
// surface-build-fixtures are binaries only; a push's main unit lane runs
// rkat in a row of its own), and a row still covers every lib and bin
// target of its packages. Checked over every row of the workspace plans and
// of each binary-only package's own push.
if (section()) {
  const LIB_KINDS = ["lib", "rlib", "cdylib", "dylib", "staticlib", "proc-macro"];
  const kinds = new Map(workspacePackages(readMetadata()).map((pkg) => [pkg.name, new Set(pkg.targets.flatMap((target) => target.kind))]));
  const binaryOnly = [...kinds].filter(([, set]) => !LIB_KINDS.some((kind) => set.has(kind))).map(([name]) => name).sort();
  assert.deepEqual(binaryOnly, ["rkat", "surface-build-fixtures"], "the workspace's binary-only packages");
  const UNIT_KEYS = ["unit_shards", "unit_feature_shards", "main_unit_shards", "main_feature_unit_shards"];
  let checked = 0;
  for (const [label, paths, extra] of [
    ["workspace push", ["Cargo.lock"], []],
    ["workspace pull request", ["Cargo.lock"], ["--event", "pull_request"]],
    ["rkat push", ["crates/meerkat-cli/src/main.rs"], []],
    ["fixtures push", ["tests/fixtures/surface-build-fixtures/src/main.rs"], []],
  ]) {
    const plan = planFor(paths, extra);
    for (const key of UNIT_KEYS) {
      for (const row of plan[key]) {
        const where = `${label}: ${key} ${row.name}`;
        // The unit jobs run `${TARGETS}` and refuse any other value.
        assert.ok(["--lib", "--bins", "--lib --bins"].includes(row.targets), `${where}: targets ${row.targets}`);
        if (key.includes("feature") || row.filter || row.partition || row.unit_part || row.known_reds) {
          assert.equal(row.empty_units, undefined, where);
        }
        const flags = row.targets.split(" ");
        const lib = row.packages.some((name) => LIB_KINDS.some((kind) => kinds.get(name).has(kind)));
        const bins = row.packages.some((name) => kinds.get(name).has("bin"));
        assert.equal(flags.includes("--lib"), lib, `${where}: --lib exactly when a package has a library`);
        // A split package's parts after the first leave its binaries to the
        // first part's row (UNIT_SPLIT_PACKAGES).
        assert.equal(flags.includes("--bins"), bins && !(row.unit_part > 1), `${where}: --bins exactly when a package has a binary`);
        checked += 1;
      }
    }
  }
  assert.ok(checked >= 40, `the check covers the workspace's unit rows (${checked})`);
  // rkat runs alone in a main unit row on a workspace push: its binary only.
  const rkat = planFor(["Cargo.lock"]).main_unit_shards.find((row) => row.packages.includes("rkat"));
  assert.deepEqual([rkat.packages, rkat.targets], [["rkat"], "--bins"]);
  const lines = Object.fromEntries(
    run(["--format", "github", "--", "Cargo.lock"]).stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]),
  );
  const mainRows = ["main_unit_shard_matrix", "main_unit_rest_shard_matrix"].flatMap((key) => JSON.parse(lines[key]).include);
  // Keep a conformance-only PR's deferral and its push job for the gate.
  // A light package like meerkat-client runs in the PR itself.
  const conformance = ["meta/crates/meta-store-conformance/src/lib.rs"];
  const pr = ["--event", "pull_request"];
  assert.deepEqual(planFor(conformance, pr).unit_deferred, ["meta-store-conformance"]);
  assert.deepEqual(planFor(conformance).main_unit_shards.map((row) => row.empty_units), ["meta-store-conformance"]);
  const client = planFor(["crates/meerkat-client/src/lib.rs"], pr);
  assert.deepEqual(client.unit_shards.map((row) => row.empty_units), ["meerkat-client"]);
  assert.equal(mainRows.find((row) => row.name === "meta-store-conformance")?.empty_units, "meta-store-conformance");
  assert.equal(mainRows.find((row) => row.packages === "-p rkat")?.empty_units, undefined);
  assert.equal(mainRows.find((row) => row.packages === "-p rkat")?.targets, "--bins", "the matrix carries a row's targets");
  // The three unit jobs run the row's targets.
  const workflow = readFileSync(resolve(root, ".github/workflows/ci.yml"), "utf8");
  for (const job of ["unit", "main-unit", "main-unit-rest"]) {
    const text = jobLines(workflow, job).join("\n");
    assert.match(text, /^ {10}TARGETS: \$\{\{ matrix\.targets \}\}$/m, `${job} reads the row's targets`);
    assert.match(text, /^ {12}"--lib"\|"--bins"\|"--lib --bins"\) ;;$/m, `${job} refuses other targets`);
    assert.match(text, /nextest run \$\{PACKAGES\} \$\{TARGETS\} --profile ci-pr/, `${job} runs them`);
    assert.doesNotMatch(text, /nextest run \$\{PACKAGES\} --lib --bins/, `${job} names no fixed targets`);
  }
}

// The nested-Cargo canaries outlast a reader row's hung-test kill: a
// reader row of their binary runs its other named tests, and a pull request
// names the canaries as left to the push's closure-tests rows (one count
// partition each).
if (section()) {
  const canaryRows = (tests) => {
    const deferred = { reader_rows: [] };
    const rows = readerRows({
      selections: [{ package: "facade", target: "test:canarybin", scope: "target", tests, features: [], paths: ["scripts/x"], reads: ["scripts/x"] }],
      result: { main_unit_shards: [], unit_packages: [], unit_shards: [], integration_suites: [] },
      byName: new Map([["facade", { name: "facade", targets: [{ name: "facade", kind: ["lib"] }, { name: "canarybin", kind: ["test"] }] }]]),
      heavyChain: new Set(),
      deferToPush: true,
      deferred,
      compiledInDocs: new Set(),
      unified: new Map([["facade", new Set()]]),
      canary: { binary: "canarybin", prefix: "downstream_" },
    });
    return [rows.map((row) => row.test_flags), deferred.reader_rows];
  };
  assert.deepEqual(canaryRows(["downstream_builds", "static_check"]), [
    ["--test canarybin -E test(/(^|::)(static_check)$/)"],
    ["facade:test:canarybin canaries"],
  ]);
  assert.deepEqual(canaryRows(["downstream_builds"]), [[], ["facade:test:canarybin canaries"]]);
  assert.deepEqual(canaryRows(null), [[], ["facade:test:canarybin canaries"]], "the whole canary binary is the push's");
  assert.deepEqual(canaryRows(["static_check"]), [["--test canarybin -E test(/(^|::)(static_check)$/)"], []]);
}

// A reader of a test target whose named tests are all #[ignore]d runs
// nothing: nextest skips an ignored test, and no lane passes a run-ignored
// setting for a reader row. The plan plans no row for it, leaves none to the
// push and names it with the attributes' reasons (reader_ignored), on a pull
// request and on a push, in the meerkat-mob chain or outside it. A named
// test that runs, or one the target's sources do not declare, keeps the row.
// A reader that names no test is never judged: a test made by a macro, or
// declared through an attribute this reading does not know, leaves no line
// it could count.
if (section()) {
  const sources = {
    held: "#[test]\n#[ignore] // needs a Python environment\nfn sdk_parity_contracts() {}\n\n#[test]\nfn runs_always() {}\n\nfn helper() {}\n",
    lane: '#[tokio::test(flavor = "multi_thread")]\n#[ignore = "lane:e2e-live"]\nasync fn first() {}\n\n#[test]\n/// A doc comment between the attributes and the function.\n#[ignore = "lane:e2e-live"]\nfn second() {}\n',
    wrapped: '#[tokio::test(\n    flavor = "multi_thread"\n)]\nasync fn runs_under_a_wrapped_attribute() {}\n\n#[test]\n#[ignore]\nfn ignored_one() {}\n',
  };
  const ignoredRows = ({ target, tests, deferToPush = true, heavy = false }) => {
    const deferred = { reader_rows: [] };
    const result = { main_unit_shards: [], unit_packages: [], unit_shards: [], integration_suites: [] };
    const rows = readerRows({
      selections: [{ package: "facade", target: `test:${target}`, scope: "target", tests, features: [], paths: ["sdk/x.py"], reads: ["sdk/"] }],
      result,
      byName: new Map([["facade", { name: "facade", targets: [{ name: "facade", kind: ["lib"] }, ...Object.keys(sources).map((name) => ({ name, kind: ["test"] }))] }]]),
      heavyChain: new Set(heavy ? ["facade"] : []),
      deferToPush,
      deferred,
      compiledInDocs: new Set(),
      unified: new Map([["facade", new Set()]]),
      targetTexts: (pkg, entry) => [sources[entry.name]],
    });
    return [rows.map((row) => row.test_flags), deferred.reader_rows, result.reader_ignored];
  };
  for (const deferToPush of [true, false]) {
    for (const heavy of [true, false]) {
      const where = `pull request ${deferToPush}, meerkat-mob chain ${heavy}`;
      assert.deepEqual(
        ignoredRows({ target: "held", tests: ["sdk_parity_contracts"], deferToPush, heavy }),
        [[], [], ["facade:test:held (ignored: needs a Python environment)"]],
        `a reader row on an ignored test is named, not planned and not left to the push (${where})`,
      );
      assert.deepEqual(
        ignoredRows({ target: "lane", tests: ["first", "second"], deferToPush, heavy }),
        [[], [], ["facade:test:lane (ignored: lane:e2e-live)"]],
        `so is a reader that names two ignored tests, a doc comment standing between one's attributes (${where})`,
      );
    }
  }
  // The row stays wherever a selected test runs or cannot be judged.
  assert.deepEqual(
    ignoredRows({ target: "held", tests: ["runs_always"] }),
    [["--test held -E test(/(^|::)(runs_always)$/)"], [], []],
    "a named test that runs keeps its row",
  );
  assert.deepEqual(ignoredRows({ target: "held", tests: ["runs_always", "sdk_parity_contracts"] })[2], [], "so does a row that names one test that runs beside an ignored one");
  assert.deepEqual(ignoredRows({ target: "held", tests: null }), [["--test held"], [], []], "and a whole target with one test that runs");
  assert.deepEqual(ignoredRows({ target: "held", tests: ["made_by_a_macro"] })[2], [], "a named test the target's sources do not declare is not judged");
  assert.deepEqual(ignoredRows({ target: "held", tests: ["helper"] })[2], [], "nor is a function of that name that is no test");
  assert.deepEqual(
    ignoredRows({ target: "wrapped", tests: ["runs_under_a_wrapped_attribute"] })[2],
    [],
    "nor is a named test whose test attribute this reading cannot tie to it (one written over several lines)",
  );
  // A reader that names no test: its whole target runs as before, even where
  // every test this reading can see is ignored.
  assert.deepEqual(ignoredRows({ target: "lane", tests: null }), [["--test lane"], [], []], "a reader of a whole target is not judged");
  assert.deepEqual(ignoredRows({ target: "lane", tests: null, heavy: true }), [[], ["facade:test:lane"], []], "and is left to the push as before in the meerkat-mob chain");
}

// Compiled-in documentation is a crate's reader of a doc in its own
// directory: another crate's reader of that doc, a test-only reader and a
// reader of a doc outside every crate are ordinary readers.
if (section()) {
  const owners = { "crates/a/skills/x/SKILL.md": "a", "crates/a/README.md": "a" };
  const keys = compiledInDocKeys(
    [
      { path: "crates/a/skills/x/SKILL.md", package: "a", scope: "package" },
      { path: "crates/a/skills/x/SKILL.md", package: "b", scope: "package" },
      { path: "crates/a/README.md", package: "a", scope: "target" },
      { path: "docs/x.mdx", package: "a", scope: "package" },
    ],
    (path) => owners[path],
  );
  assert.deepEqual([...keys], ["crates/a/skills/x/SKILL.md\0a"]);
}

// A reader in library, binary or build-script code of a binary-only
// package (the class rkat's main unit row hit): its row names only the
// target kinds the package has.
if (section()) {
  const byName = new Map([["binonly", { name: "binonly", targets: [{ name: "binonly", kind: ["bin"] }, { name: "it", kind: ["test"] }] }]]);
  const rowsFor = (deferToPush) =>
    readerRows({
      selections: [{ package: "binonly", target: "bin:binonly", scope: "package", tests: null, features: [], paths: ["docs/x.mdx"], reads: ["docs/"] }],
      result: { main_unit_shards: [], unit_packages: [], unit_shards: [], integration_suites: [] },
      byName,
      heavyChain: new Set(),
      deferToPush,
      deferred: { reader_rows: [] },
      compiledInDocs: new Set(),
      unified: new Map([["binonly", new Set()]]),
    }).map((row) => `${row.package_flags} | ${row.test_flags}`);
  assert.deepEqual(rowsFor(false), ["-p binonly | --bins"], "a push with no main unit lane runs its bins, not --lib");
  assert.deepEqual(rowsFor(true), ["-p binonly | --bins"], "a pull request runs its bins and leaves its test targets to the push");
  // A library reader of a package without a library is an inventory error,
  // never a --lib row.
  assert.throws(
    () =>
      readerRows({
        selections: [{ package: "binonly", target: "lib", scope: "target", tests: null, features: [], paths: ["docs/x.mdx"], reads: ["docs/"] }],
        result: { main_unit_shards: [], unit_packages: [], unit_shards: [], integration_suites: [] },
        byName,
        heavyChain: new Set(),
        deferToPush: false,
        deferred: { reader_rows: [] },
        compiledInDocs: new Set(),
        unified: new Map([["binonly", new Set()]]),
      }),
    /names the library of binonly, which has none/,
  );
}

// The two-wave lanes in ci.yml: each lane's rest wave is a copy of its job
// that differs only in its key, its needs (the stagger job), its row count
// and its matrix. The short lanes wait for stagger on pushes and dispatches,
// and accept its intentional skip on PRs. The gate waits for every wave.
if (section()) {
  const workflow = readFileSync(resolve(root, ".github/workflows/ci.yml"), "utf8");
  const ready = "!cancelled() && needs.changes.result == 'success' && needs.stagger.result == (github.event_name == 'pull_request' && 'skipped' || 'success')";
  for (const [job, firstCount, restCount, matrix, restMatrix] of [
    ["clippy", "shard_first_count", "shard_rest_count", "shard_matrix", "shard_rest_matrix"],
    ["main-unit", "main_unit_first_count", "main_unit_rest_count", "main_unit_shard_matrix", "main_unit_rest_shard_matrix"],
    ["closure-tests", "closure_test_first_count", "closure_test_rest_count", "closure_test_matrix", "closure_test_rest_matrix"],
    ["feature-check", "feature_check_first_count", "feature_check_rest_count", "feature_check_matrix", "feature_check_rest_matrix"],
  ]) {
    const first = jobLines(workflow, job);
    const rest = jobLines(workflow, `${job}-rest`);
    assert.equal(first.length, rest.length, `${job}: the rest wave has the job's lines`);
    first.forEach((line, index) => {
      const twin = rest[index];
      if (line === twin) return;
      if (line === "    needs: changes") return assert.equal(twin, "    needs: [changes, stagger]", `${job}: the rest wave waits for the stagger job`);
      if (line.startsWith("    if: ")) {
        assert.ok(line.includes(`needs.changes.outputs.${firstCount} != '0'`), `${job}: the first wave runs when it holds rows`);
        const condition = line.slice("    if: ${{ ".length, -3).replace(/^needs\.changes\.result == 'success' && /, "");
        return assert.equal(twin, "    if: ${{ " + ready + " && (" + condition.replace(firstCount, restCount) + ") }}", `${job}: the rest wave runs when it holds rows, on the job's condition`);
      }
      if (line.startsWith("      matrix: ")) {
        assert.equal(line, `      matrix: \${{ fromJSON(needs.changes.outputs.${matrix}) }}`, `${job}: first-wave matrix`);
        return assert.equal(twin, `      matrix: \${{ fromJSON(needs.changes.outputs.${restMatrix}) }}`, `${job}: rest matrix`);
      }
      assert.fail(`${job}: the rest wave differs from the job in ${JSON.stringify(line)} / ${JSON.stringify(twin)}`);
    });
  }
  // Bind the ordinary runner lines and the narrow prefix on release PR
  // workloads separately. In particular a retry can reuse classifier
  // outputs, so its current attempt and actor must be checked on the job.
  const releasePrJobs = [
    "tlc-audits", "clippy", "clippy-rest", "unit", "integration",
    "feature-check", "feature-check-rest", "wasm-check", "example-web",
  ];
  for (const name of releasePrJobs) {
    const lines = jobLines(workflow, name).filter((line) => line.startsWith("    runs-on:"));
    assert.equal(lines.length, 1);
    assert.ok(lines[0].startsWith("    runs-on: ${{ " + releasePrPrefix), name);
    if (name === "wasm-check") {
      assert.equal(lines[0], "    runs-on: ${{ " + releasePrPrefix + "'ubuntu-24.04' }}");
    }
  }
  assert.equal(workflow.split("needs.changes.outputs.release_pr == ").length - 1, releasePrJobs.length);
  assert.equal(workflow.split('fromJSON(\'["self-hosted","meerkat-gcp"]\')').length - 1, releasePrJobs.length);
  assert.ok(jobLines(workflow, "changes").includes("      release_pr: ${{ steps.release_pool.outputs.eligible }}"));
  const pushRunnerLines = new Set([
    "    runs-on: ${{ github.event_name != 'pull_request' && fromJSON(vars.MEERKAT_CI_PUSH_RUNNER || '\"ubuntu-24.04\"') || 'ubuntu-24.04' }}",
    "    runs-on: ${{ github.event_name != 'pull_request' && vars.MEERKAT_CI_PUSH_RUNNER != '' && fromJSON(vars.MEERKAT_CI_PUSH_RUNNER || '\"ubuntu-24.04\"') || (contains(matrix.packages, '-p meerkat-meta') && fromJSON(vars.MEERKAT_CI_META_UNIT_RUNNER || '\"ubuntu-24.04\"') || 'ubuntu-24.04') }}",
  ]);
  const pushRunnerReads = workflow
    .split("\n")
    .filter((line) => line.includes("vars.MEERKAT_CI_PUSH_RUNNER") && !line.trim().startsWith("#"));
  const releaseClassifier =
    "    runs-on: \"${{ github.event_name == 'push' && github.ref == 'refs/heads/main' && startsWith(github.event.head_commit.message, 'Release Core and Meta ') && contains(github.event.head_commit.message, 'CI-Plan: workspace') && fromJSON(vars.MEERKAT_CI_PUSH_RUNNER || '\\\"ubuntu-24.04\\\"') || 'ubuntu-24.04' }}\"";
  assert.deepEqual(
    jobLines(workflow, "changes").filter((line) => line.startsWith("    runs-on:")),
    [releaseClassifier],
    "only a release push to main can route change classification to the push runner",
  );
  const pushRunnerJobs = pushRunnerReads.filter(
    (line) => line.startsWith("    runs-on: ") && line !== releaseClassifier,
  );
  assert.equal(pushRunnerReads.filter((line) => line === releaseClassifier).length, 1);
  assert.equal(pushRunnerJobs.length, 17, "seventeen Cargo jobs choose the push runner");
  for (const line of pushRunnerJobs) {
    assert.ok(pushRunnerLines.has(line.replace(releasePrPrefix, "")), `a runs-on line reads the push runner outside its two bound forms: ${line}`);
  }
  assert.deepEqual(
    pushRunnerReads.filter((line) => !line.startsWith("    runs-on: ")),
    ["          PUSH_RUNNER: ${{ vars.MEERKAT_CI_PUSH_RUNNER }}",
     "          CARGO_LANE_RUNNER: ${{ vars.MEERKAT_CI_PUSH_RUNNER }}"],
    "only the hosted release PR policy and the attestation also read the push runner",
  );
  // The feature-check rows are compile-only, but a row whose objects are not
  // in sccache yet runs long: the rkat+6 matrix row took 41m23s cold on
  // dispatch 39211283488 and was cancelled at the old 45-minute cap on main
  // push 39213218053 after its commands had run 44m29s, and after a release
  // version bump the rkat+5 matrix row was cancelled at the next cap, 60
  // minutes, on main push 47526839753 with seven of its eight commands done
  // in 51m27s. Both waves allow exactly 120 minutes: room for such a row,
  // and no more, so a hung row still fails.
  for (const job of ["feature-check", "feature-check-rest"]) {
    const timeout = jobLines(workflow, job).find((line) => /^    timeout-minutes: \d+$/.test(line));
    assert.equal(
      timeout,
      "    timeout-minutes: 120",
      `${job}: ${timeout?.trim() ?? "no timeout-minutes"}, not 120 (a feature row that is cold after a version bump takes over 60 minutes, and a longer cap only delays a hung row)`,
    );
  }
  // A product's rustdoc row documents the product's whole dependency graph,
  // and that graph grows with the products. `Rustdoc (connect 1/2, 5 crates,
  // all features)` took 55m57s on main push 48281723968 and was cancelled at
  // the old 60-minute cap on the next one, 48319089466, with no finding
  // printed: a row without a verdict, where the round's product evidence
  // needs one. Its neighbour ended 107 seconds under that cap. The job runs
  // on a push or a dispatch only and allows exactly 90 minutes: room for such
  // a row, and no more, so a hung row still fails.
  {
    const timeout = jobLines(workflow, "rustdoc").find((line) => /^    timeout-minutes: /.test(line));
    assert.equal(
      timeout,
      "    timeout-minutes: 90",
      `rustdoc: ${timeout?.trim() ?? "no timeout-minutes"}, not 90 (a product's row that took 56 minutes one push was cancelled at 60 on the next, and a longer cap only delays a hung row)`,
    );
  }
  // The integration suites, the example web suites and the confinement lane
  // compile cold on the first push or dispatch of a tree that changes
  // meerkat-core: a pull request keeps its caps, a push or dispatch gets
  // caps sized from the cold runs (the comments beside each job). The
  // published floor compiles cold on the first push after a Core release,
  // when the registry copies of the new version are in no cache yet.
  for (const [job, pullRequest, push] of [
    ["integration", 30, 150],
    ["example-web", 25, 100],
    ["mcp-confinement-positive", 40, 50],
    ["published-floor", 60, 180],
  ]) {
    const timeout = jobLines(workflow, job).find((line) => /^    timeout-minutes: /.test(line));
    assert.equal(
      timeout,
      `    timeout-minutes: \${{ github.event_name == 'pull_request' && ${pullRequest} || ${push} }}`,
      `${job}: ${timeout?.trim() ?? "no timeout-minutes"}, not ${pullRequest} minutes on a pull request and ${push} on a push or dispatch`,
    );
  }
  // The Clippy jobs' limit is a row's, not the job's. A row that names
  // meerkat-meta and lints every target (the swap step and the lint step's
  // META_ROW select it) runs one build job on a runner with less than 48 GiB
  // of memory, so its two long checks, the library and the library test
  // target, run one after the other there; that row gets 300 minutes on
  // every event. Every other row keeps a pull request's 90 minutes and a
  // push's or a dispatch's 120. The rows are the planner's own, and both
  // waves carry the same line.
  {
    const selects = "contains(matrix.packages, '-p meerkat-meta') && contains(matrix.targets, '--all-targets')";
    const matrixRow = (args, name) => {
      const lines = Object.fromEntries(
        run(["--format", "github", ...args]).stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]),
      );
      const row = bothWaves(lines, "shard_matrix", "shard_rest_matrix").find((candidate) => candidate.name === name);
      assert.ok(row, `the plan of ${args.join(" ")} holds a Clippy row named ${name}`);
      return row;
    };
    const cases = [
      // Selected: a pull request's downstream row, and a push's own row.
      ["pull_request", matrixRow(["--event", "pull_request", "--", "crates/meerkat-mob-mcp/src/lib.rs"], "downstream meta+1"), 300],
      ["push", matrixRow(["--event", "push", "--", "meta/crates/meerkat-meta/src/lib.rs"], "meta"), 300],
      // Not selected: a pull request's own Meta row (library and binaries),
      // and a push's row that does not name meerkat-meta.
      ["pull_request", matrixRow(["--event", "pull_request", "--", "meta/crates/meerkat-meta/src/lib.rs"], "meta"), 90],
      ["push", matrixRow(["--event", "push", "--", "crates/meerkat-core/src/lib.rs"], "core"), 120],
    ];
    assert.deepEqual(
      cases.map(([event, row]) => [event, row.packages.includes("-p meerkat-meta") && row.targets.includes("--all-targets")]),
      [["pull_request", true], ["push", true], ["pull_request", false], ["push", false]],
      "the four rows are a selected and an unselected row of each event",
    );
    for (const job of ["clippy", "clippy-rest"]) {
      const lines = jobLines(workflow, job);
      const timeout = lines.find((line) => /^    timeout-minutes: /.test(line));
      const perRow = /^    timeout-minutes: \$\{\{ (.+) && (\d+) \|\| \(github\.event_name == 'pull_request' && (\d+) \|\| (\d+)\) \}\}$/.exec(timeout ?? "");
      const perEvent = /^    timeout-minutes: \$\{\{ github\.event_name == 'pull_request' && (\d+) \|\| (\d+) \}\}$/.exec(timeout ?? "");
      assert.ok(perRow || perEvent, `${job}: ${timeout?.trim() ?? "no timeout-minutes"} is neither a row's limit nor an event's`);
      const [selected, pullRequest, push] = perRow ? perRow.slice(2).map(Number) : [null, ...perEvent.slice(1).map(Number)];
      const limit = (event, row) => {
        if (selected !== null && row.packages.includes("-p meerkat-meta") && row.targets.includes("--all-targets")) return selected;
        return event === "pull_request" ? pullRequest : push;
      };
      assert.deepEqual(
        cases.filter(([event, row, minutes]) => limit(event, row) !== minutes).map(([event, row, minutes]) => `${row.name} (${row.packages}, ${row.targets}) on a ${event}: ${limit(event, row)} minutes, not ${minutes}`),
        [],
        `${job}: a row that names meerkat-meta and lints every target gets 300 minutes, every other row 90 on a pull request and 120 on a push`,
      );
      assert.equal(perRow?.[1], selects, `${job}: the limit selects its row by the condition of the swap step and of the lint step`);
      assert.ok(lines.includes(`        if: \${{ ${selects} }}`), `${job}: the swap step runs for the rows the limit selects`);
      assert.ok(lines.includes(`          META_ROW: \${{ ${selects} }}`), `${job}: the lint step sets the build jobs of the rows the limit selects`);
      // The lint step itself, run with a stub scripts/repo-cargo that prints
      // its arguments and, before them, the build-job limit it was given. A
      // row the limit selects gets its job count from the runner's memory,
      // which the step reads from the file its MEMINFO names: one job below
      // 48 GiB, so that meerkat-meta's library and its library test target
      // are checked one after the other (a hosted runner has 15 GiB), and
      // eight from 48 GiB on. A memory the step cannot read counts as small.
      // Every other row keeps Cargo's own job count, and the lint command is
      // the same on every runner.
      {
        const step = lines.indexOf("      - name: Clippy (changed packages, the shard's targets, all features)");
        assert.ok(step >= 0, `${job}: the job has its lint step`);
        const script = lines.indexOf("        run: |", step);
        assert.ok(script > step, `${job}: the lint step runs a script`);
        const body = [];
        for (const line of lines.slice(script + 1)) {
          if (!line.startsWith("          ")) break;
          body.push(line.slice(10));
        }
        assert.ok(
          lines.slice(step, script).includes("          MEMINFO: /proc/meminfo"),
          `${job}: the lint step reads the runner's memory from /proc/meminfo`,
        );
        const scratch = mkdtempSync(join(tmpdir(), "clippy-lint-step-"));
        try {
          mkdirSync(join(scratch, "scripts"));
          writeFileSync(
            join(scratch, "scripts", "repo-cargo"),
            '#!/usr/bin/env bash\necho "${CARGO_BUILD_JOBS:+CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS} }$*"\n',
            { mode: 0o755 },
          );
          const meminfo = (name, text) => {
            const path = join(scratch, name);
            writeFileSync(path, text);
            return path;
          };
          const total = (kib) => `MemTotal:       ${kib} kB\nMemFree:          1234 kB\n`;
          // The caller's own job count, if it has one, is not the step's.
          const callerEnv = { ...process.env };
          delete callerEnv.CARGO_BUILD_JOBS;
          const command = (metaRow, memory) => {
            const result = spawnSync("bash", ["-c", body.join("\n")], {
              cwd: scratch,
              encoding: "utf8",
              env: { ...callerEnv, PACKAGES: "-p a -p b", TARGETS: "--all-targets", META_ROW: String(metaRow), MEMINFO: memory },
            });
            assert.equal(result.status, 0, `${job}: the lint step failed: ${result.stderr}`);
            return result.stdout.trim().split("\n").at(-1);
          };
          const lint = "clippy -p a -p b --no-deps --all-targets --all-features -- -D warnings";
          const gib = 1024 * 1024;
          const hosted = meminfo("hosted", total(16379872));
          const large = meminfo("large", total(123633908));
          const memories = [
            ["a hosted runner's 15.6 GiB", hosted, 1],
            ["a runner of 117.9 GiB", large, 8],
            ["exactly 48 GiB", meminfo("at", total(48 * gib)), 8],
            ["one KiB under 48 GiB", meminfo("under", total(48 * gib - 1)), 1],
            ["a file without a MemTotal line", meminfo("none", "MemFree:          1234 kB\n"), 1],
            ["a MemTotal that is no number", meminfo("words", "MemTotal:       much kB\n"), 1],
            ["a file that is not there", join(scratch, "absent"), 1],
          ];
          for (const [label, memory, jobs] of memories) {
            assert.equal(
              command(true, memory),
              `CARGO_BUILD_JOBS=${jobs} ${lint}`,
              `${job}: the row the limit selects, on ${label}, lints with ${jobs} build job${jobs === 1 ? "" : "s"}`,
            );
          }
          for (const memory of [hosted, large]) {
            assert.equal(command(false, memory), lint, `${job}: a row the limit does not select keeps Cargo's own job count`);
          }
        } finally {
          rmSync(scratch, { recursive: true, force: true });
        }
      }
    }
  }
  // A pull request that leaves the web wasm to the push still runs the Web
  // SDK's type and unit tests: every step after them that needs Rust, the
  // wasm or a browser runs only when the plan builds the wasm.
  {
    const steps = [];
    for (const line of jobLines(workflow, "example-web")) {
      const name = /^      - name: (.*)$/.exec(line);
      if (name) steps.push({ name: name[1], lines: [] });
      else if (steps.length > 0) steps.at(-1).lines.push(line);
    }
    const wasmGate = "        if: ${{ needs.changes.outputs.example_web_wasm == 'true' }}";
    const ungated = steps.filter((step) => !step.lines.includes(wasmGate)).map((step) => step.name);
    assert.deepEqual(
      ungated,
      ["Checkout", "Setup Node", "Install the Web SDK", "Web SDK type and unit tests"],
      "only the checkout, Node and the Web SDK's type and unit tests run without the wasm",
    );
    // Preserve the cheap checks on every selected job. On a full run,
    // discover browser setup failures before paying for the wasm build.
    let previous = -1;
    for (const name of [
      "Web SDK type and unit tests",
      "Install example dependencies",
      "Install Playwright Chromium",
      "Build the Web SDK wasm",
      "Direct WASM runtime browser contracts",
      "WASM package lifecycle and natural process shutdown",
      "031 wasm mini diplomacy suite",
      "032 wasm WebCM agent suite",
      "033 office demo suites",
    ]) {
      const matches = steps.filter((step) => step.name === name);
      assert.equal(matches.length, 1, `expected one example-web step: ${name}`);
      const position = steps.indexOf(matches[0]);
      assert.ok(position > previous, `example-web step out of order: ${name}`);
      previous = position;
    }
    const unitTests = steps.find((step) => step.name === "Web SDK type and unit tests");
    assert.ok(unitTests.lines.includes("        run: npm test"), "the Web SDK's type and unit tests run npm test");
    assert.ok(
      steps.some((step) => step.name === "Build the Web SDK wasm" && step.lines.includes("        run: npm run build:wasm")),
      "the wasm build is its own gated step",
    );
    assert.ok(
      workflow.includes("      example_web_wasm: ${{ steps.plan.outputs.example_web_wasm }}\n"),
      "the classification job exports example_web_wasm",
    );
    assert.ok(
      jobLines(workflow, "wasm-timers").includes(
        "    if: ${{ !cancelled() && needs.changes.result == 'success' && needs.stagger.result == (github.event_name == 'pull_request' && 'skipped' || 'success') && ((github.event_name == 'push' && needs.changes.outputs.release_projection != 'true' && needs.changes.outputs.core_paths_changed == 'true') || needs.changes.outputs.example_web_wasm == 'true') }}",
      ),
      "the WASM timer lane, which compiles the same closure, runs with the web wasm build (a push that changes only a product's tree runs neither)",
    );
  }
  // Every run checks the generated BUILD files against their inputs: the
  // bazel-graph job's query and --nobuild build accept a stale graph that is
  // still valid, and the commit hook is local and never sees a merge commit.
  // Format + governance runs on every event, and the step has no condition.
  const governance = jobLines(workflow, "fmt-governance");
  assert.ok(!governance.some((line) => /^    if: /.test(line)), "Format + governance runs on every event");
  const freshness = governance.indexOf("      - name: Generated Bazel BUILD files are current");
  assert.ok(freshness >= 0, "Format + governance checks that the generated Bazel BUILD files are current");
  const nextStep = governance.findIndex((line, index) => index > freshness && /^      - /.test(line));
  assert.deepEqual(
    governance.slice(freshness + 1, nextStep === -1 ? governance.length : nextStep),
    ["        run: node scripts/generate-bazel-rust-builds.mjs --check"],
    "the BUILD freshness step runs the generator's check and nothing else, on every run",
  );
  const stagger = jobLines(workflow, "stagger").join("\n");
  assert.match(stagger, /^    needs: changes$/m, "the stagger job follows the classification");
  assert.match(stagger, /^    if: \$\{\{ github\.event_name != 'pull_request' \}\}$/m);
  assert.match(stagger, /^        run: sleep 30$/m);
  assert.ok(jobLines(workflow, "ratchets").includes("    if: ${{ " + ready + " }}"));
  for (const job of ["ratchets", "integration", "governed-jsonl", "sdk-host", "example-web", "wasm-timers", "bazel-graph", "published-floor", "connect-checks"]) {
    assert.ok(jobLines(workflow, job).includes("    needs: [changes, stagger]"), `${job} is a short lane: it waits for the stagger job`);
  }
  for (const job of ["wasm-check", "governance-gates", "mcp-confinement-positive", "tlc-audits", "main-unit-archive-build", "clippy", "main-unit", "closure-tests", "feature-check", "rustdoc", "closure-check"]) {
    assert.ok(jobLines(workflow, job).includes("    needs: changes"), `${job} starts with the first wave`);
  }
  const gate = jobLines(workflow, "gate");
  for (const job of ["stagger", "clippy-rest", "main-unit-rest", "closure-tests-rest", "feature-check-rest"]) {
    assert.ok(gate.includes(`      - ${job}`), `the gate waits for ${job}`);
  }
  // The closure check runs one job per product's part of the closure, from
  // the plan's matrix, and each job checks its own part.
  const closureCheck = jobLines(workflow, "closure-check");
  assert.ok(
    closureCheck.includes("      matrix: ${{ fromJSON(needs.changes.outputs.closure_check_matrix) }}"),
    "the closure check runs the plan's parts",
  );
  assert.ok(closureCheck.includes("          CLOSURE: ${{ matrix.packages }}"), "each closure-check job checks its own part");
  // A row that asks for all targets gets --all-targets, and time for them.
  assert.ok(closureCheck.includes("          ROW_TARGETS: ${{ matrix.targets }}"), "each closure-check job checks its row's targets");
  assert.ok(
    closureCheck.some((line) => line.includes('"${ROW_TARGETS}" == "all"')) &&
      closureCheck.some((line) => line.includes("targets+=(--all-targets)")),
    "a row whose targets are all checks every target",
  );
  assert.ok(closureCheck.includes("          ROW_FEATURES: ${{ matrix.features }}"), "each closure-check job checks its row's features");
  // Each closure-check job uploads its sccache log under a name of its own:
  // after a Core change a product's two parts (every feature, default
  // features) share the product, and a second upload under one name fails.
  {
    const upload = closureCheck.find((line) => line.startsWith("          name: sccache-log-closure-check-"));
    assert.ok(upload, "the closure-check job uploads its sccache log");
    const template = upload.trim().slice("name: ".length);
    const planned = run(["--format", "github", "--", "crates/meerkat-core/src/lib.rs"]);
    assert.equal(planned.status, 0, planned.stderr);
    const outputs = Object.fromEntries(
      planned.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]),
    );
    const rows = JSON.parse(outputs.closure_check_matrix).include;
    assert.ok(rows.some((row) => row.features === "default"), "a Core change plans default-feature closure-check rows");
    const names = rows.map((row) =>
      template.replace(/\$\{\{ matrix\.([a-z_]+) \}\}/g, (_, key) => {
        assert.ok(Object.hasOwn(row, key), `the closure-check matrix carries ${key}, which the upload name reads`);
        return String(row[key]);
      }),
    );
    assert.equal(new Set(names).size, names.length, `each closure-check job uploads its sccache log under a name of its own: ${names.join(", ")}`);
  }
  // The check step itself, run with a stub scripts/repo-cargo that prints
  // its arguments, and before them the build-job limit it was given: each
  // row checks its part's targets with its features. One row gets a
  // build-job count: Meta's part with every target and every feature. The
  // count follows the runner's memory, which the step reads from the file
  // its MEMINFO names (the rule is pinned with the unit jobs' steps, further
  // down): one job on a hosted runner, whose two long checks, meerkat-meta's
  // library and its library test target, then run one after the other, and
  // eight on a runner of 48 GiB or more. META_ROW is the step's own
  // condition, read from the workflow and evaluated on a row as GitHub
  // evaluates it (contains() and == on strings, without regard to case),
  // and the rows are the planner's.
  {
    const step = closureCheck.indexOf("      - name: Check the reverse-dependency closure");
    assert.ok(step >= 0, "the closure-check job has its check step");
    const run = closureCheck.indexOf("        run: |", step);
    assert.ok(run > step, "the check step runs a script");
    const body = [];
    for (const line of closureCheck.slice(run + 1)) {
      if (!line.startsWith("          ")) break;
      body.push(line.slice(10));
    }
    const conditions = closureCheck.slice(step, run).filter((line) => line.startsWith("          META_ROW: "));
    assert.equal(conditions.length, 1, "the check step sets META_ROW once");
    const condition = /^ {10}META_ROW: \$\{\{ (.+) \}\}$/.exec(conditions[0])?.[1];
    assert.ok(condition, `META_ROW is one expression: ${conditions[0].trim()}`);
    const selected = (row) =>
      condition.split(" && ").every((term) => {
        const holds = /^contains\(matrix\.([a-z_]+), '([^']*)'\)$/.exec(term);
        const equals = /^matrix\.([a-z_]+) == '([^']*)'$/.exec(term);
        assert.ok(holds || equals, `this selftest does not model the term ${term} of META_ROW`);
        const [, key, text] = holds ?? equals;
        assert.ok(Object.hasOwn(row, key), `the closure-check matrix carries ${key}, which META_ROW reads`);
        const value = String(row[key]).toLowerCase();
        return holds ? value.includes(text.toLowerCase()) : value === text.toLowerCase();
      });
    const plannedRows = (path) => {
      const planned = spawnSync("node", [classifier, "--event", "push", "--format", "github", "--", path], { cwd: root, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
      assert.equal(planned.status, 0, planned.stderr);
      const line = planned.stdout.split("\n").find((candidate) => candidate.startsWith("closure_check_matrix="));
      assert.ok(line, `the push plan of ${path} has a closure-check matrix`);
      return JSON.parse(line.slice("closure_check_matrix=".length)).include;
    };
    const shape = (row) => [row.product, row.targets, row.features];
    // After a Core change: one row selected, the four others not.
    const afterCore = plannedRows("crates/meerkat-core/src/lib.rs");
    assert.deepEqual(
      afterCore.filter(selected).map(shape),
      [["meta", "all", "all"]],
      "after a Core change one closure-check row gets a build-job count: Meta's part, every target, every feature",
    );
    assert.ok(afterCore.filter(selected).every((row) => row.packages.split(" ").includes("meerkat-meta")), "the row with a build-job count checks meerkat-meta");
    assert.deepEqual(
      afterCore.filter((row) => !selected(row)).map(shape).sort(),
      [["connect", "all", "all"], ["connect", "all", "default"], ["core", "lib", "all"], ["meta", "all", "default"]],
      "Core's part, Connect's two parts and Meta's default-features part keep Cargo's own job count",
    );
    // Without a Core change a part checks lib and bin targets only, so no
    // library test target stands beside meerkat-meta's library: no row is
    // selected.
    for (const path of ["meta/crates/meerkat-meta/src/lib.rs", "connect/crates/meerkat-connect/src/lib.rs"]) {
      const rows = plannedRows(path);
      assert.ok(rows.length > 0 && rows.every((row) => row.targets === "lib"), `${path}: a push without a Core change checks lib and bin targets`);
      assert.deepEqual(rows.filter(selected).map((row) => row.name), [], `${path}: no closure-check row gets a build-job count`);
    }
    const scratch = mkdtempSync(join(tmpdir(), "closure-check-step-"));
    try {
      mkdirSync(join(scratch, "scripts"));
      writeFileSync(
        join(scratch, "scripts", "repo-cargo"),
        '#!/usr/bin/env bash\necho "${CARGO_BUILD_JOBS:+CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS} }$*"\n',
        { mode: 0o755 },
      );
      const meminfo = (name, kib) => {
        const path = join(scratch, name);
        writeFileSync(path, `MemTotal:       ${kib} kB\nMemFree:          1234 kB\n`);
        return path;
      };
      const hosted = meminfo("hosted", 16379872);
      const large = meminfo("large", 123633908);
      // The caller's own job count, if it has one, is not the step's.
      const callerEnv = { ...process.env };
      delete callerEnv.CARGO_BUILD_JOBS;
      const command = (row, memory = hosted) => {
        const result = spawnSync("bash", ["-c", body.join("\n")], {
          cwd: scratch,
          encoding: "utf8",
          env: {
            ...callerEnv,
            CLOSURE: row.packages,
            ROW_TARGETS: row.targets,
            ROW_FEATURES: row.features,
            META_ROW: String(selected(row)),
            MEMINFO: memory,
            CLOSURE_CHECK_TARGETS: "lib",
          },
        });
        assert.equal(result.status, 0, `the check step failed: ${result.stderr}`);
        // The check is the step's last line: a row that is given a job
        // count prints the count and the memory it read before it.
        return result.stdout.trim().split("\n").at(-1);
      };
      const part = (targets, features) => ({ packages: "-p a -p b", targets, features });
      assert.equal(command(part("lib", "all")), "check -p a -p b --all-features", "Core's part: lib and bin targets, every feature");
      assert.equal(command(part("all", "all")), "check -p a -p b --all-targets --all-features", "a product's part after a Core change: every target, every feature");
      assert.equal(command(part("all", "default")), "check -p a -p b --all-targets", "and every target with the product's default features");
      // The planner's own rows: the selected one runs with the job count of
      // its runner's memory, and no other row's command is given one.
      for (const [label, memory, jobs] of [
        ["a hosted runner's 15.6 GiB", hosted, 1],
        ["a runner of 117.9 GiB", large, 8],
      ]) {
        const commands = afterCore.map((row) => command(row, memory));
        assert.deepEqual(
          commands,
          afterCore.map(
            (row) =>
              `${shape(row).join(",") === "meta,all,all" ? `CARGO_BUILD_JOBS=${jobs} ` : ""}check ${row.packages}` +
              `${row.targets === "all" ? " --all-targets" : ""}${row.features === "all" ? " --all-features" : ""}`,
          ),
          `after a Core change, on ${label}, only Meta's every-target, every-feature part is given a job count: ${jobs}`,
        );
        assert.equal(commands.filter((line) => line.includes("CARGO_BUILD_JOBS")).length, 1, `on ${label} one row of five is given a job count`);
      }
    } finally {
      rmSync(scratch, { recursive: true, force: true });
    }
  }
  assert.ok(
    workflow.includes("      closure_check_matrix: ${{ steps.plan.outputs.closure_check_matrix }}\n"),
    "the classification job exports closure_check_matrix",
  );
}

// A job that sets up sccache through the repository's action names its
// compiler wrapper itself, in a RUSTC_WRAPPER of the job: sccache, or, in the
// jobs of ci.yml that run the planner's rows over its packages (the two
// Clippy jobs and the six that build or check those rows),
// scripts/ci-clippy-sccache-wrapper. The action reads that name when it has
// to leave a job without sccache (the release could not be downloaded, or its
// server did not start): sccache becomes an empty wrapper, and the other
// wrapper stays, over a pass-through, because a lint, a build or a check of
// meerkat-meta's library test target aborts without the dependency graph
// that wrapper gives it (scripts/test-setup-sccache-ci.sh runs both). So a
// third kind of wrapper fails here until the action's fallback knows it,
// those jobs must name that wrapper, and no step of a job that uses the
// action may write a RUSTC_WRAPPER of its own. meta-ci.yml's three jobs that
// build one part of the same target on a pull request keep sccache itself:
// with the graph that compilation held 13.8 and 14.7 GiB on two hosts, too
// much for their runner's 16 GiB. This row reads lines, so such a workflow
// may name the variable in one spelling only, `RUSTC_WRAPPER: <wrapper>` on a
// line of an `env`: a key in quotes, a flow mapping or a line of a script
// that sets or unsets it would name or write a wrapper that was never
// compared here, and fails for that. A line may read the variable, in the
// forms `reads` lists: a read names no wrapper.
if (section()) {
  const workflows = resolve(root, ".github/workflows");
  const clippyWrapper = "${{ github.workspace }}/scripts/ci-clippy-sccache-wrapper";
  // `${RUSTC_WRAPPER}` and `${RUSTC_WRAPPER:-<word>}` in a script, and
  // `env.RUSTC_WRAPPER` in an expression. A mention that is left on a line
  // once these are taken out names, sets or unsets the variable (`:=` assigns)
  // or reads it in a form that is not read here: `$RUSTC_WRAPPER`, or a
  // default that is more than a word, since a command in it could write.
  const reads = /\$\{RUSTC_WRAPPER(?::-[\w./-]*)?\}|\benv\.RUSTC_WRAPPER\b/g;
  const withoutReads = (line) => line.replace(reads, "");
  const namesTheVariable = (line) => !line.trim().startsWith("#") && withoutReads(line).includes("RUSTC_WRAPPER");
  // The reading itself, on lines no workflow has today.
  for (const [line, named] of [
    ['echo "wrapper: ${RUSTC_WRAPPER}"', false],
    ['echo "wrapper: ${RUSTC_WRAPPER:-none}"', false],
    ['echo "${RUSTC_WRAPPER}" "${RUSTC_WRAPPER:-/usr/bin/sccache}"', false],
    ["if: ${{ env.RUSTC_WRAPPER == 'sccache' }}", false],
    ["# RUSTC_WRAPPER: sccache", false],
    ['echo "wrapper: $RUSTC_WRAPPER"', true],
    ['echo "wrapper: ${RUSTC_WRAPPER:-not set}"', true],
    ['echo "wrapper: ${RUSTC_WRAPPER:-$(date)}"', true],
    ['echo "${RUSTC_WRAPPER:+set}"', true],
    [': "${RUSTC_WRAPPER:=sccache}"', true],
    ["unset RUSTC_WRAPPER", true],
    ["RUSTC_WRAPPER= cargo clippy", true],
    ['"RUSTC_WRAPPER": sccache', true],
    ["'RUSTC_WRAPPER': sccache", true],
    ["env: { RUSTC_WRAPPER: sccache }", true],
    ["CARGO_BUILD_RUSTC_WRAPPER: sccache", true],
    ["RUSTC_WRAPPER: ${{ env.RUSTC_WRAPPER }}", true],
    ["DIR: ${{ env.RUSTC_WRAPPER_DIR }}", true],
  ]) {
    assert.equal(
      namesTheVariable(`          ${line}`),
      named,
      `${line}: ${named ? "names, sets or unsets the variable, or reads it in a form that is not read here" : "only reads the variable, or is a comment"}`,
    );
  }
  const users = readdirSync(workflows)
    .filter((name) => /\.ya?ml$/.test(name))
    .map((name) => ({ name, text: readFileSync(join(workflows, name), "utf8") }))
    .filter(({ text }) => text.includes("uses: ./.github/actions/setup-sccache-ci"));
  assert.ok(users.some(({ name }) => name === "ci.yml"), "ci.yml sets up sccache through the repository's action");
  for (const { name, text } of users) {
    // Nightly still has jobs with the Mozilla action. Only those jobs
    // clear the wrapper themselves when that action fails to install.
    const mentions = text.split(/(?=^  [a-z0-9-]+:$)/m).flatMap((block) => {
      const legacy = name === "nightly.yml" && block.includes("uses: mozilla-actions/sccache-action@") &&
        !block.includes("uses: ./.github/actions/setup-sccache-ci");
      return block.split("\n").filter((line) =>
        namesTheVariable(line) && !(legacy && line.trim() === 'echo "RUSTC_WRAPPER=" >> "${GITHUB_ENV}"'));
    });
    assert.deepEqual(
      mentions.filter((line) => withoutReads(line).includes("RUSTC_WRAPPER=")).map((line) => line.trim()),
      [],
      `${name}: no step of a job that uses the sccache action writes RUSTC_WRAPPER itself; a line that only prints it must not spell \`RUSTC_WRAPPER=\``,
    );
    assert.deepEqual(
      mentions.filter((line) => !/^ +RUSTC_WRAPPER: \S/.test(line)).map((line) => line.trim()),
      [],
      `${name}: a workflow that uses the sccache action names RUSTC_WRAPPER only as \`RUSTC_WRAPPER: <wrapper>\` on a line of an env, and reads it only as \${RUSTC_WRAPPER}, \${RUSTC_WRAPPER:-<word>} or env.RUSTC_WRAPPER`,
    );
    const wrappers = mentions.map((line) => line.trim().slice("RUSTC_WRAPPER: ".length));
    assert.ok(wrappers.length > 0, `${name}: a job that sets up sccache names its RUSTC_WRAPPER`);
    assert.deepEqual(
      [...new Set(wrappers.filter((wrapper) => wrapper !== "sccache" && wrapper !== clippyWrapper))],
      [],
      `${name}: a RUSTC_WRAPPER beside the sccache action is sccache or the Clippy wrapper`,
    );
  }
  const ci = users.find(({ name }) => name === "ci.yml").text;
  const nightly = users.find(({ name }) => name === "nightly.yml").text;
  for (const job of ["release-stack-budget", "e2e-system"]) {
    const lines = jobLines(nightly, job);
    assert.deepEqual(stepLines(nightly, job, "Setup sccache"), stepLines(ci, "ratchets", "Setup sccache"),
      `${job} uses the same cache policy and namespace as Linux CI`);
    assert.deepEqual(lines.filter((line) => line.includes("SCCACHE_GHA_ENABLED")), ['      SCCACHE_GHA_ENABLED: "false"']);
    assert.ok(lines.includes("      SCCACHE_GCS_BUCKET_NAME: ${{ vars.MEERKAT_SCCACHE_GCS_BUCKET }}"));
    assert.ok(lines.includes("      RUSTC_WRAPPER: sccache") && lines.includes("      RUST_LANE_ID: ci"));
    assert.ok(!lines.some((line) => line.includes("mozilla-actions/sccache-action")));
    assert.ok(lines.includes('          cache-targets: "false"'));
  }
  assert.deepEqual(stepLines(nightly, "e2e-system", "Real-binary system lane"), ["        run: make e2e-system"]);
  assert.deepEqual(stepLines(nightly, "release-stack-budget", "RPC router tests on a 1 MiB release stack"), [
    "        shell: bash",
    "        run: |",
    "          set -euo pipefail",
    '          MEERKAT_MCP_TEST_SERVER="$(scripts/mcp-test-server-fixture)"',
    "          export MEERKAT_MCP_TEST_SERVER",
    "          make stack-budget-release",
  ]);

  // The same wrapper gives meerkat-meta's library test target rustc's
  // dependency graph in a build and in a check too: without it that one
  // compilation passes the compiler's 32-bit task limit, as a unit row's did.
  // So every job that runs the planner's rows over `${PACKAGES}` or
  // `${CLOSURE}`, and so can be handed that package, names the wrapper.
  const rowJobs = [...ci.matchAll(/^ {2}([a-z0-9-]+):$/gm)]
    .map(([, job]) => job)
    .filter((job) =>
      jobLines(ci, job).some((line) => /repo-cargo (?:nextest (?:run|archive)|clippy|check) \$\{(?:PACKAGES|CLOSURE)\}/.test(line)),
    );
  assert.deepEqual(
    rowJobs,
    ["clippy", "clippy-rest", "unit", "integration", "main-unit", "main-unit-rest", "main-unit-archive-build", "closure-check"],
    "the jobs of ci.yml that run the planner's rows over its packages",
  );
  for (const job of rowJobs) {
    const lines = jobLines(ci, job);
    assert.ok(lines.includes(`      RUSTC_WRAPPER: ${clippyWrapper}`), `${job}: the job's RUSTC_WRAPPER is the Clippy wrapper`);
    // Once, for the whole job: a step that named a wrapper of its own, were
    // it sccache itself, would lint, build or check without that wrapper.
    // Every line of the job that names the variable counts, whatever its
    // spelling.
    assert.deepEqual(
      lines.filter((line) => namesTheVariable(line)),
      [`      RUSTC_WRAPPER: ${clippyWrapper}`],
      `${job}: the job names its RUSTC_WRAPPER once, for the whole job, and no step of it names another`,
    );
    assert.ok(
      lines.includes("        uses: ./.github/actions/setup-sccache-ci"),
      `${job}: the job sets up sccache through the repository's action`,
    );
  }
}

// Format + governance ends with the Mintlify parse and link check of the docs
// site (docs/) and of Meta's source pages (meta/docs): Node.js 22, then the
// mint version the Meta mirror's publication pins, so an MDX error fails the
// pull request rather than the publication after the merge. Each directory's
// .mintignore keeps its internal records, which MDX cannot parse, out of it.
if (section()) {
  const workflow = readFileSync(resolve(root, ".github/workflows/ci.yml"), "utf8");
  const publish = readFileSync(resolve(root, ".github/workflows/publish-meta-docs.yml"), "utf8");
  const pin = publish.match(/npx --yes (mint@[0-9.]+) broken-links/);
  assert.ok(pin, "the Meta docs publication pins its mint version");
  const mint = pin[1].replaceAll(".", "\\.");
  const expected = [
    /^      - name: Setup Node\.js for the Mintlify docs parse$/,
    /^        uses: actions\/setup-node@[0-9a-f]{40} # v\d+$/,
    /^        with:$/,
    /^          node-version: "22"$/,
    /^      - name: Mintlify parse and links \(docs\)$/,
    /^        working-directory: docs$/,
    new RegExp(`^        run: npx --yes ${mint} broken-links$`),
    /^      - name: Mintlify parse and links \(meta\/docs\)$/,
    /^        working-directory: meta\/docs$/,
    new RegExp(`^        run: npx --yes ${mint} broken-links$`),
  ];
  const tail = jobLines(workflow, "fmt-governance").slice(-expected.length);
  tail.forEach((line, index) =>
    assert.match(line, expected[index], `Format + governance ends with the Mintlify docs parse (line ${index + 1} of ${expected.length})`),
  );
  for (const dir of ["docs", "meta/docs"]) {
    const ignored = readFileSync(resolve(root, dir, ".mintignore"), "utf8").split("\n");
    assert.ok(ignored.includes("internal/"), `${dir}/.mintignore keeps the internal records out of the parse`);
  }
}

// Feature-gated unit suites: the default-feature unit lanes cannot run a
// test behind a non-default feature, so every Rust-relevant push to main
// carries every suite as an extra main unit row, and a pull request carries
// the suites of a changed package that runs its unit tests there.
if (section()) {
  // A suite built `with` other packages names them after its own, and its
  // features by package.
  const featureFlags = /^-p (\S+)((?: -p \S+)*) --features ([a-z0-9-]+\/)?[a-z0-9-]+(,([a-z0-9-]+\/)?[a-z0-9-]+)*$/;
  const facade = planFor(["crates/meerkat/src/experimental_gpt_live.rs"]);
  assert.ok(facade.main_feature_unit_shards.length >= 2, "main carries the feature suites");
  for (const suite of facade.main_feature_unit_shards) {
    const match = featureFlags.exec(suite.package_flags);
    assert.ok(match, `feature suite ${suite.name} flags: ${suite.package_flags}`);
    const features = suite.package_flags.split(" --features ")[1].split(",");
    assert.ok(
      features.every((feature) => (match[2] ? feature.startsWith(`${match[1]}/`) : !feature.includes("/"))),
      `${suite.name} names its features by package exactly when it builds with other packages`,
    );
    assert.deepEqual(suite.packages, [match[1]], `${suite.name} runs exactly its package`);
    assert.ok(suite.packages[0] in facade.package_model, `${suite.name} names a workspace package`);
  }
  const names = facade.main_feature_unit_shards.map((suite) => suite.name);
  assert.equal(new Set(names).size, names.length, "feature suite names are unique (they name matrix rows and artifacts)");
  assert.ok(
    facade.main_feature_unit_shards.some((suite) => suite.packages[0] === "meerkat" && suite.features.includes("openai-live")),
    "the facade's public GPT Live suite is on main",
  );
  // The facade runs its unit tests in the pull request, so its suites do too.
  assert.deepEqual(
    unitOf(facade).suites.map((suite) => suite.packages[0]).filter((name) => name !== "meerkat"),
    [],
    "only the changed package's suites join the pull request",
  );
  assert.ok(unitOf(facade).suites.some((suite) => suite.features.includes("openai-live")), "the facade touch runs its GPT Live suite in the pull request");
  // meerkat-openai's realtime adapter (live.rs, text_adapter.rs) is behind
  // `realtime`, which neither its default features nor its `live` suite
  // enable: its own suite runs those tests in the pull request and on main.
  const openai = planFor(["crates/meerkat-openai/src/live.rs"], ["--event", "pull_request"]);
  const realtime = (suites) => suites.filter((suite) => suite.packages[0] === "meerkat-openai" && suite.features.includes("realtime"));
  assert.equal(realtime(unitOf(openai).suites).length, 1, "a pull request that changes meerkat-openai runs its realtime suite");
  assert.equal(realtime(facade.main_feature_unit_shards).length, 1, "main runs meerkat-openai's realtime suite");
  // meerkat-contracts' schema tests (emit.rs and the schema rows of its wire
  // modules) are behind `schema`, which its own unit row leaves off: its
  // suite runs them in the pull request and on main, beside that row.
  const contracts = planFor(["crates/meerkat-contracts/src/wire/mob.rs"], ["--event", "pull_request"]);
  const schema = (suites) => suites.filter((suite) => suite.packages[0] === "meerkat-contracts" && suite.features.includes("schema"));
  assert.deepEqual(
    schema(unitOf(contracts).suites).map((suite) => [suite.name, suite.package_flags, suite.targets]),
    [["contracts[schema]", "-p meerkat-contracts --features schema", "--lib --bins"]],
    "a pull request that changes meerkat-contracts runs its schema suite",
  );
  assert.ok(
    unitOf(contracts).shards.some((shard) => shard.packages.includes("meerkat-contracts")),
    "and keeps the package's own unit row, the default-feature build",
  );
  assert.equal(schema(facade.main_feature_unit_shards).length, 1, "main runs meerkat-contracts' schema suite");
  // Three packages keep unit tests behind a feature their own unit row leaves
  // off (meerkat-schedule and meerkat-workgraph `schema`, meerkat-store
  // `sqlite`). A main push ran them only where the row the package was packed
  // into resolved the feature through another member, so each has a suite of
  // its own: in a pull request that changes the package, and on every push
  // that reaches Core, whichever package it changes. A pull request that
  // changes another package, and a push that reaches no Core package, run
  // none of them.
  const ownFeatureSuites = [
    ["meerkat-schedule", "crates/meerkat-schedule/src/types.rs", ["schedule[schema]", "-p meerkat-schedule --features schema", "--lib"]],
    ["meerkat-workgraph", "crates/meerkat-workgraph/src/types.rs", ["workgraph[schema]", "-p meerkat-workgraph --features schema", "--lib"]],
    ["meerkat-store", "crates/meerkat-store/src/sqlite_store.rs", ["store[sqlite]", "-p meerkat-store --features sqlite", "--lib"]],
  ];
  const ownFeatureRows = (suites) => suites
    .filter((suite) => ownFeatureSuites.some(([, , [name]]) => name === suite.name))
    .map((suite) => [suite.name, suite.package_flags, suite.targets]);
  const allOwnFeatureRows = ownFeatureSuites.map(([, , row]) => row);
  for (const [name, source, row] of ownFeatureSuites) {
    assert.deepEqual(
      ownFeatureRows(unitOf(planFor([source], ["--event", "pull_request"])).suites),
      [row],
      `a pull request that changes ${name} runs its own feature suite and no other package's`,
    );
    assert.deepEqual(
      ownFeatureRows(planFor([source], ["--event", "push"]).main_feature_unit_shards),
      allOwnFeatureRows,
      `a push that changes ${name} runs the three feature suites`,
    );
  }
  // The pushes whose packed rows stopped resolving those features when a
  // member left meerkat-core's row (UNIT_ROWS_APART), and the whole workspace.
  for (const [label, changed] of [
    ["the whole workspace", [".github/workflows/ci.yml"]],
    ["meerkat-contracts", ["crates/meerkat-contracts/src/wire/mob.rs"]],
    ["meerkat-tools", ["crates/meerkat-tools/src/lib.rs"]],
    ["meerkat-runtime", ["crates/meerkat-runtime/src/lib.rs"]],
    ["meerkat-comms", ["crates/meerkat-comms/src/lib.rs"]],
  ]) {
    assert.deepEqual(
      ownFeatureRows(planFor(changed, ["--event", "push"]).main_feature_unit_shards),
      allOwnFeatureRows,
      `a push that changes ${label} runs the three feature suites`,
    );
  }
  assert.deepEqual(
    ownFeatureRows(unitOf(contracts).suites),
    [],
    "a pull request that changes another package runs none of them",
  );
  assert.deepEqual(
    ownFeatureRows(planFor(["meta/crates/meerkat-meta/src/lib.rs"], ["--event", "push"]).main_feature_unit_shards),
    [],
    "a push that reaches no Core package runs none of them",
  );
  // meerkat-meta's library test binary compiles in parts (UNIT_SPLIT_PACKAGES):
  // its own unit row and each of its feature suites are rows of its parts,
  // `<row> part k of n`, each with the split feature and its own part
  // feature; the first part keeps the bin targets and the others run the lib
  // tests alone. No row compiles the whole library test binary.
  {
    const meta = planFor(["meta/crates/meerkat-meta/src/lib.rs"], ["--event", "push"]);
    const metaRows = [...meta.main_unit_shards, ...meta.main_feature_unit_shards].filter((row) => row.packages.includes("meerkat-meta"));
    const split = UNIT_SPLIT_PACKAGES.find((entry) => entry.package === "meerkat-meta");
    assert.ok(split, "meerkat-meta's unit rows are split");
    const suites = FEATURE_UNIT_SUITES.filter((suite) => suite.package === "meerkat-meta");
    const expected = [
      ["meta", []],
      ...suites.map((suite) => [`meta[${suite.id}]`, suite.features]),
    ].flatMap(([name, features]) =>
      Array.from({ length: split.parts }, (_, index) => [
        `${name} part ${index + 1} of ${split.parts}`,
        `-p meerkat-meta --features ${[...features, split.split, `${split.part}${index + 1}`].join(",")}`,
        index === 0 ? "--lib --bins" : "--lib",
      ]),
    );
    assert.deepEqual(
      metaRows.map((row) => [row.name, row.package_flags, row.targets]),
      expected,
      "every Meta unit row is a part row: its features, the split feature and its part",
    );
    for (const row of metaRows) {
      assert.ok(
        row.package_flags.split(" --features ")[1].split(",").includes(split.split),
        `${row.name} does not compile the whole library test binary`,
      );
    }
    // The parts stand for the rows they replace (unitPartLanes checks each
    // part against its row): the package's own row and its suites.
    assert.deepEqual(
      unitPartLanes(metaRows, "meta parts").map((row) => [row.name, row.package_flags]),
      [["meta", "-p meerkat-meta"], ...suites.map((suite) => [`meta[${suite.id}]`, featureSuiteFlags(suite)])],
    );
    // Each test runs in one part: the first part's rows carry no filter (they
    // run every test they compile, the ungated modules' included), and each
    // other part's rows select the tests under that part's own modules, which
    // the part list names once each (scripts/unit-test-parts.py keeps the
    // list equal to the gates in the source).
    const list = unitPartList(split);
    for (const row of metaRows) {
      if (row.unit_part === 1) {
        assert.equal(row.filter, undefined, `${row.name} runs every test it compiles`);
      } else {
        assert.equal(row.filter, `test(/^(${list.modules[String(row.unit_part)].join("|")})::/)`, `${row.name} runs its own modules' tests`);
      }
    }
    const listed = Object.values(list.modules).flat();
    assert.equal(new Set(listed).size, listed.length, "no module is in two parts");
    for (const module of listed) {
      assert.ok(!listed.some((other) => other !== module && other.startsWith(`${module}::`)), `${module} holds no other listed module`);
    }
    const parts = spawnSync("python3", ["-I", join(root, "scripts/unit-test-parts.py"), "check"], { cwd: root, encoding: "utf8" });
    assert.equal(parts.status, 0, `scripts/unit-test-parts.py check failed: ${parts.stdout}${parts.stderr}`);
    // The check's own rules, on a fixture crate: it refuses a part attribute
    // it cannot read as the gate of a top-level `mod`, whose code would
    // compile in one part and be selected by no later part's row.
    const partsSelftest = spawnSync("python3", ["-I", join(root, "scripts/unit-test-parts-selftest.py")], { cwd: root, encoding: "utf8" });
    assert.equal(partsSelftest.status, 0, `scripts/unit-test-parts-selftest.py failed: ${partsSelftest.stdout}${partsSelftest.stderr}`);
    // Meta CI's own legs of the same parts (meta-ci.yml) take their filter
    // from the tool: it is the planner's, part by part.
    for (let part = 1; part <= split.parts; part += 1) {
      const said = spawnSync("python3", ["-I", join(root, "scripts/unit-test-parts.py"), "filter", String(part)], { cwd: root, encoding: "utf8" });
      assert.equal(said.status, 0, said.stderr);
      assert.equal(
        said.stdout.trim(),
        metaRows.find((row) => row.unit_part === part).filter ?? "",
        `scripts/unit-test-parts.py filter ${part} is the filter of the planner's part ${part} rows`,
      );
    }
    // The split features leave test modules out and must reach no other
    // build. The plan refuses them in the default set, behind another
    // feature, with an expansion of their own, in a workspace dependency,
    // and when the declared part features are not exactly the planned ones.
    assert.deepEqual(split.subsets, ["unit-voice", "unit-extension"]);
    const names = [split.split, ...Array.from({ length: split.parts }, (_, index) => `${split.part}${index + 1}`), ...split.subsets];
    const real = WORKSPACE_BY_NAME.get("meerkat-meta");
    const withFeatures = (features) => new Map([...WORKSPACE_BY_NAME, ["meerkat-meta", { ...real, features }]]);
    const all = [...WORKSPACE_BY_NAME.values()];
    checkUnitSplitPackages(WORKSPACE_BY_NAME, all);
    assert.deepEqual(
      Object.keys(real.features).filter((feature) => feature === split.split || feature.startsWith(split.part) || split.subsets.includes(feature)).sort(),
      [...names].sort(),
      "meerkat-meta declares the split feature, each numbered part and both feature subsets",
    );
    for (const feature of names) assert.deepEqual(real.features[feature], [], `${feature} enables nothing`);
    assert.throws(
      () => checkUnitSplitPackages(withFeatures({ ...real.features, "openai-live": [...real.features["openai-live"], "unit-voice"] }), all),
      /feature openai-live enables unit-voice: a unit split feature is named by a unit row only/,
    );
    assert.throws(
      () => checkUnitSplitPackages(withFeatures({ ...real.features, "extension-state": [...real.features["extension-state"], "unit-extension"] }), all),
      /feature extension-state enables unit-extension: a unit split feature is named by a unit row only/,
    );
    assert.throws(
      () => checkUnitSplitPackages(withFeatures({ ...real.features, default: [...(real.features.default ?? []), split.split] }), all),
      /feature default enables unit-split: a unit split feature is named by a unit row only, never by the default set/,
    );
    assert.throws(
      () => checkUnitSplitPackages(withFeatures({ ...real.features, "openai-live": [...real.features["openai-live"], names[1]] }), all),
      /feature openai-live enables unit-part-1: a unit split feature is named by a unit row only/,
    );
    assert.throws(
      () => checkUnitSplitPackages(withFeatures({ ...real.features, [names[1]]: ["openai-live"] }), all),
      /feature unit-part-1 must enable nothing/,
    );
    assert.throws(
      () => checkUnitSplitPackages(withFeatures({ ...real.features, [`${split.part}${split.parts + 1}`]: [] }), all),
      /needs exactly the features/,
    );
    assert.throws(
      () => checkUnitSplitPackages(WORKSPACE_BY_NAME, [
        ...all,
        { name: "consumer", dependencies: [{ name: "meerkat-meta", features: [split.split] }] },
      ]),
      /consumer requests meerkat-meta\/unit-split through a dependency/,
    );
    // No release workflow, release script or Makefile names one: a shipped
    // build's features are written out there (meta-release.yml builds the
    // gateways with `--features openai-live`), so none can be made with a
    // split feature.
    const named = new RegExp(`(^|[^A-Za-z0-9_-])(${names.join("|")})([^A-Za-z0-9_-]|$)`);
    const releaseFiles = [
      ...readdirSync(join(root, ".github/workflows")).filter((name) => name.includes("release")).map((name) => `.github/workflows/${name}`),
      ...readdirSync(join(root, "scripts")).filter((name) => name.startsWith("release")).map((name) => `scripts/${name}`),
      ...readdirSync(join(root, "meta/scripts")).filter((name) => name.includes("release")).map((name) => `meta/scripts/${name}`),
      "Makefile",
      "meta/Makefile",
    ];
    assert.ok(releaseFiles.includes(".github/workflows/meta-release.yml") && releaseFiles.includes(".github/workflows/release.yml"));
    for (const path of releaseFiles) {
      const hit = readFileSync(join(root, path), "utf8").split("\n").findIndex((line) => named.test(line));
      assert.equal(hit, -1, `${path}:${hit + 1} names a unit split feature: no release build may be made with one`);
    }
    assert.match("--features openai-live,unit-split", named, "the scan finds a split feature in a feature list");
  }
  for (const suite of unitOf(facade).suites) {
    assert.ok(suite.estimated_minutes <= facade.pr_unit_budget_minutes, `${suite.name} fits the pull-request budget`);
  }
  const github = run(["--format", "github", "--", "crates/meerkat/src/experimental_gpt_live.rs"]);
  assert.equal(github.status, 0, github.stderr);
  const lines = Object.fromEntries(github.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  const unitRows = JSON.parse(lines.unit_shard_matrix).include;
  // The main unit rows of both waves (long rows first).
  const mainRows = [
    ...JSON.parse(lines.main_unit_shard_matrix).include,
    ...JSON.parse(lines.main_unit_rest_shard_matrix).include,
  ];
  assert.equal(Number(lines.main_unit_shard_count), mainRows.length);
  assert.equal(Number(lines.main_unit_first_count) + Number(lines.main_unit_rest_count), mainRows.length);
  // A push's unit matrix holds only the placeholder row; its unit rows are
  // main matrix rows.
  assert.equal(Number(lines.unit_shard_count), 0);
  assert.deepEqual(unitRows, [{ name: "none", packages: "" }]);
  assert.equal(Number(lines.unit_rows_on_main_count), unitOf(facade).shards.length + unitOf(facade).suites.length);
  assert.equal(mainRows.length, facade.main_unit_shards.length + facade.main_feature_unit_shards.length);
  for (const suite of facade.main_feature_unit_shards) {
    assert.ok(mainRows.some((row) => row.name === suite.name && row.packages === suite.package_flags), `main matrix row for ${suite.name}`);
  }

  // A heavy-chain package defers its suites with its unit tests.
  const mob = planFor(["crates/meerkat-mob/src/lib.rs"]);
  assert.deepEqual(mob.unit_feature_shards, [], "no pull-request feature suite may compile meerkat-mob");
  // meerkat-mob's default lane and its feature suite run as archived lanes:
  // built once, executed in partitions.
  assert.ok(
    !mob.main_feature_unit_shards.some((suite) => suite.packages[0] === "meerkat-mob"),
    "mob's suite leaves the packed feature rows",
  );
  assert.deepEqual(
    mob.main_archive_builds.map((build) => build.package_flags),
    [testRowFlags("-p meerkat-mob"), testRowFlags("-p meerkat-mob --features experimental-gpt-live,schema")],
    "mob's default lane and feature suite build archives on main",
  );
  const mobGithub = run(["--format", "github", "--", "crates/meerkat-mob/src/lib.rs"]);
  assert.equal(mobGithub.status, 0, mobGithub.stderr);
  const mobLines = Object.fromEntries(mobGithub.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  assert.equal(Number(mobLines.main_archive_build_count), JSON.parse(mobLines.main_archive_build_matrix).include.length);
  assert.equal(Number(mobLines.main_archive_run_count), JSON.parse(mobLines.main_archive_run_matrix).include.length);
  // meerkat-connect builds meerkat-mob through toolkit-mobkit's native host,
  // so a Connect change runs its Console suite on the push, never in the
  // pull request.
  const connectLib = "connect/crates/meerkat-connect/src/lib.rs";
  const connectPr = planFor([connectLib], ["--event", "pull_request"]);
  assert.ok(connectPr.package_model["meerkat-connect"].heavy_chain, "meerkat-connect's unit lane compiles meerkat-mob");
  assert.deepEqual(connectPr.unit_feature_shards, [], "a Connect pull request runs no feature suite");
  assert.ok(
    planFor([connectLib]).main_feature_unit_shards.some((suite) => suite.package_flags === "-p meerkat-connect --features console"),
    "a Connect push runs its Console suite",
  );
  // Its Console process controls (resources::local_round) run a synthetic
  // protocol child under an explicitly selected Python and refuse to guess
  // one, so every unit job selects it, whichever wave or event holds the row.
  // A row of a Connect package whose tests read it selects the qualified
  // interpreter scripts/connect-test-python prepares (this checkout's Connect
  // and Meta Python SDKs, MCP 2.2.0) instead, also as the shared setup native
  // case's TOOLKIT_D5_TEST_PYTHON. The tests see them only when the shell
  // that runs nextest exported them first: in that step, before the nextest
  // command.
  // The integration job runs those lib tests too, in reader rows (a change
  // of the reader inventory selects every reader, meerkat-toolkit's lib among
  // them, and a push without a main unit lane gets the lib rows of
  // meerkat-connect and toolkit-mobkit), so it selects the Python the same way.
  const unitJobs = readFileSync(resolve(root, ".github/workflows/ci.yml"), "utf8");
  for (const job of ["unit", "main-unit", "main-unit-rest", "integration"]) {
    const jobBody = jobLines(unitJobs, job);
    assert.match(
      jobBody.join("\n"),
      /^ {10}TOOLKIT_SHARED_TEST_PYTHON="\$\(command -v python3\)"\n {10}export TOOLKIT_SHARED_TEST_PYTHON$/m,
      `${job} selects the Python of Connect's Console process controls`,
    );
    assert.match(
      jobBody.join("\n"),
      /^ {10}connect_python="\$\(scripts\/connect-test-python --if-needed "\$\{RUNNER_TEMP\}\/connect-test-python" \$\{PACKAGES\}\)"\n {10}if \[\[ -n "\$\{connect_python\}" \]\]; then\n {12}export TOOLKIT_SHARED_TEST_PYTHON="\$\{connect_python\}" TOOLKIT_D5_TEST_PYTHON="\$\{connect_python\}"$/m,
      `${job} selects the qualified Python of a Connect row, for the shared setup native case too`,
    );
    const exportAt = jobBody.indexOf("          export TOOLKIT_SHARED_TEST_PYTHON");
    const qualifiedAt = jobBody.findIndex((line) => line.startsWith("            export TOOLKIT_SHARED_TEST_PYTHON="));
    const nextestAt = jobBody.findIndex((line) => line.includes("nextest run"));
    assert.ok(
      exportAt >= 0 && exportAt < qualifiedAt && qualifiedAt < nextestAt,
      `${job} exports the Python, then a Connect row's qualified one, before nextest runs`,
    );
    assert.ok(
      !jobBody.slice(exportAt, nextestAt).some((line) => /^ {6}- /.test(line)),
      `${job} exports the Python in the step that runs nextest`,
    );
  }
  // The script prepares the interpreter only for a row that selects a package
  // whose tests read it (Connect's meerkat-connect, toolkit-mobkit and
  // meerkat-toolkit rows); it prints nothing, and needs no network, for any
  // other row. A relative directory, refused before anything is created,
  // shows which rows reach the preparation.
  const connectPython = (flags) =>
    spawnSync(join(root, "scripts/connect-test-python"), ["--if-needed", "relative-dir", ...flags], { cwd: root, encoding: "utf8" });
  for (const flags of [
    ["-p", "meerkat-core", "-p", "meerkat-runtime"],
    ["-p", "toolkit-catalog"],
    ["-p", "toolkit-package"],
    ["-p", "toolkit-store"],
    ["--workspace", "--exclude", "meerkat-connect", "--exclude", "toolkit-mobkit", "--exclude", "meerkat-toolkit"],
  ]) {
    const prepared = connectPython(flags);
    assert.deepEqual([prepared.status, prepared.stdout, prepared.stderr], [0, "", ""], `no Connect test Python for ${flags.join(" ")}`);
  }
  for (const flags of [
    ["-p", "meerkat-connect"],
    ["-p", "meerkat-connect", "--features", "console"],
    ["-p", "toolkit-mobkit"],
    ["-p", "toolkit-mobkit", "-p", "meerkat-connect", "--features", "toolkit-mobkit/native-host"],
    ["-p", "meerkat-toolkit"],
    ["--workspace"],
  ]) {
    const prepared = connectPython(flags);
    assert.equal(prepared.status, 2, `the Connect test Python for ${flags.join(" ")}: ${prepared.stderr}`);
    assert.match(prepared.stderr, /DIR must be an absolute path/, `the Connect test Python for ${flags.join(" ")}`);
  }
  // The integration job passes the script its row's package flags, so the
  // reader rows of those packages reach the preparation too: the ones a
  // change of the reader inventory selects in a pull request (meerkat-toolkit's
  // lib; the rows that compile meerkat-mob wait for the push), and on a push
  // with no main unit lane the lib rows of all three.
  const connectPythonReaders = ["meerkat-connect", "meerkat-toolkit", "toolkit-mobkit"];
  for (const [extra, expected] of [
    [["--event", "pull_request"], ["meerkat-toolkit"]],
    [[], connectPythonReaders],
  ]) {
    const rows = planFor(["scripts/ci-non-rust-readers.json"], extra).reader_rows.filter((row) =>
      row.packages.some((name) => connectPythonReaders.includes(name)),
    );
    assert.deepEqual(
      [...new Set(rows.flatMap((row) => row.packages))].sort(),
      expected,
      `the packages whose reader rows read the selected Python (${extra.join(" ") || "push"})`,
    );
    for (const row of rows) {
      const prepared = connectPython(row.package_flags.split(" "));
      assert.equal(prepared.status, 2, `the Connect test Python for ${row.name}: ${prepared.stderr}`);
      assert.match(prepared.stderr, /DIR must be an absolute path/, `the Connect test Python for ${row.name}`);
    }
  }
  // Its packages are an exact, hash-pinned closure: every requirement names
  // one version and its wheel's sha256, mcp==2.2.0 among them, and the script
  // installs only those, so pip resolves nothing.
  const pins = readFileSync(resolve(root, "scripts/connect-test-python-requirements.txt"), "utf8")
    .split("\n")
    .map((line) => line.split("#")[0].trim())
    .filter(Boolean);
  for (const pin of pins) {
    assert.match(pin, /^[a-z0-9-]+==[^\s=]+ --hash=sha256:[0-9a-f]{64}$/, `connect-test-python pins ${pin} exactly, with its hash`);
  }
  assert.ok(pins.some((pin) => pin.startsWith("mcp==2.2.0 ")), "connect-test-python pins mcp==2.2.0");
  assert.match(
    readFileSync(resolve(root, "scripts/connect-test-python"), "utf8"),
    /--require-hashes --no-deps --only-binary=:all: -r "\$\{requirements\}"/,
    "connect-test-python installs the pinned closure only",
  );
  // An unrelated leaf change carries no pull-request suite; docs carry none anywhere.
  assert.deepEqual(planFor(["crates/meerkat-sqlite/src/lib.rs"]).unit_feature_shards, []);
  const docs = planFor(["docs/index.mdx"]);
  assert.deepEqual(docs.unit_feature_shards, []);
  assert.deepEqual(docs.main_feature_unit_shards, []);
}

// Integration suites: a directly changed trigger package runs the suite's
// tests/*.rs binaries; a leaf change and docs run none; workspace mode runs
// every suite; the github output carries the matrix rows.
if (section()) {
  const names = (plan) => plan.integration_suites.map((suite) => suite.packages[0]);
  assert.deepEqual(
    names(planFor(["crates/meerkat-runtime/src/lib.rs"])),
    ["meerkat-runtime", "meerkat-machine-codegen", "meerkat", "meerkat", "meerkat-integration-tests", "meerkat-authorization"],
  );
  assert.deepEqual(
    names(planFor(["crates/meerkat-machine-schema/src/lib.rs"])),
    ["meerkat-runtime", "meerkat-machine-codegen", "meerkat-machine-kernels", "meerkat-authorization"],
    "a machine schema or DSL change runs the runtime, codegen parity, kernel oracle and authorization suites",
  );
  assert.deepEqual(
    names(planFor(["crates/meerkat-mob/src/lib.rs"])),
    ["meerkat-machine-codegen", "meerkat-integration-tests"],
    "mob runs the codegen parity suite and the gpt-live replays",
  );
  assert.deepEqual(names(planFor(["crates/meerkat-machine-codegen/tests/runtime_alphabet_parity.rs"])), ["meerkat-machine-codegen"]);
  assert.deepEqual(
    names(planFor(["crates/meerkat-files/src/lifecycle.rs"])),
    ["meerkat-machine-codegen"],
    "the file upload lifecycle runs the runtime schema parity suite",
  );
  // The store and cold-restart suites follow every store backend change.
  assert.deepEqual(names(planFor(["crates/meerkat-sqlite/src/lib.rs"])), ["meerkat"]);
  const store = planFor(["crates/meerkat-store/src/lib.rs"]);
  assert.deepEqual(names(store), ["meerkat", "meerkat"]);
  assert.equal(store.integration_suites[0].name, "meerkat-store-restart");
  // The governed realm suite follows its store, runtime and MCP owners.
  assert.equal(store.integration_suites[1].name, "meerkat-governed-realm");
  assert.match(store.integration_suites[1].package_flags, /^-p meerkat --features .*\blocal-authorization\b/);
  assert.match(store.integration_suites[1].test_flags, /^--test governed_realm$/);
  assert.match(store.integration_suites[0].package_flags, /^-p meerkat --features .*\bsession-store\b/);
  assert.match(store.integration_suites[0].test_flags, /--test cold_restart_resume_after_compaction\b/);
  // The compaction rows against a model's context window (the projection,
  // the context refusal and their stored cadence) run with them.
  assert.match(store.integration_suites[0].test_flags, /--test compaction_context_window\b/);
  assert.deepEqual(names(planFor(["crates/meerkat-tools/src/lib.rs"])), ["meerkat-authorization"]);
  assert.deepEqual(names(planFor(["docs/index.mdx"])), []);
  // meerkat-connect's console composition target needs `console`, which the
  // closure-tests rows never enable: its own suite runs it on the push, for
  // a change to Connect or to the Console it drives, and a pull request
  // leaves it to the push (it compiles meerkat-mob).
  for (const path of [
    "connect/crates/meerkat-connect/tests/mobkit_setup_member.rs",
    "meta/crates/meerkat-meta/src/lib.rs",
  ]) {
    const push = planFor([path], ["--event", "push"]);
    const console = push.integration_suites.find((suite) => suite.name === "connect-console-composition");
    assert.ok(console, `${path} runs the Connect console composition suite`);
    assert.equal(console.package_flags, "-p meerkat-connect --features console");
    assert.equal(console.test_flags, "--test mobkit_setup_member");
    assert.equal(console.paired_with, "connect[console]");
    assert.ok(!push.row_products.integration.some((row) => row.name === console.name));
    assert.ok(push.row_products.main_unit.some((row) => row.name === console.paired_with && row.product === "connect"));
    const github = run(["--format", "github", "--event", "push", "--", path]);
    assert.equal(github.status, 0, github.stderr);
    const lines = Object.fromEntries(github.stdout.trim().split("\n").map((line) =>
      [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
    const paired = bothWaves(lines, "main_unit_shard_matrix", "main_unit_rest_shard_matrix")
      .filter((row) => row.composition_tests);
    assert.deepEqual(paired.map((row) => [row.name, row.packages, row.targets, row.composition_tests]), [
      [console.paired_with, console.package_flags, "--lib --bins", console.test_flags],
    ]);
    assert.ok(!JSON.parse(lines.integration_matrix).include.some((row) => row.name === console.name));
    // Any change in selection must leave the original integration job intact.
    const { paired_with, ...suite } = console;
    const { composition_tests, ...unit } = push.main_feature_unit_shards.find((row) => row.name === paired_with);
    assert.equal(composition_tests, suite.test_flags);
    for (const units of [[], [unit, unit], [{ ...unit, partition: "count:1/2" }], [{ ...unit, package_flags: "-p meerkat-connect" }]]) {
      const separate = { ...suite };
      pairConnectConsole({ event: "push", rust_changed: true, integration_suites: [separate], main_feature_unit_shards: units });
      assert.equal(separate.paired_with, undefined);
    }
  }
  const consolePr = planFor(["connect/crates/meerkat-connect/tests/mobkit_setup_member.rs"], ["--event", "pull_request"]);
  assert.ok(!names(consolePr).includes("meerkat-connect"), "a pull request runs no suite that compiles meerkat-mob");
  assert.ok(consolePr.deferred_to_push.integration_suites.includes("connect-console-composition"));
  assert.deepEqual(
    names(planFor(["Cargo.toml"])),
    ["machine-dsl-tests", "machine-dsl-tests", "meerkat-runtime", "meerkat-machine-codegen", "xtask", "meerkat-machine-kernels", "meerkat", "meerkat", "meerkat", "meerkat-rpc", "meerkat-integration-tests", "meerkat-authorization", "meerkat-connect"],
    "workspace mode runs every suite",
  );
  // Config layering, core construction and facade changes must execute both
  // regressions; an RPC-only change selects its own test binary.
  const limitNames = (plan) => plan.integration_suites
    .map((suite) => suite.name)
    .filter((name) => ["standalone-turn-lifecycle", "rpc-configured-turn-limit"].includes(name));
  for (const path of [
    "crates/meerkat-core/src/config.rs",
    "crates/meerkat-core/src/agent/builder.rs",
    "crates/meerkat/src/factory.rs",
    "crates/meerkat/tests/standalone_turn_lifecycle.rs",
  ]) {
    assert.deepEqual(limitNames(planFor([path])), ["standalone-turn-lifecycle", "rpc-configured-turn-limit"], `${path} runs both limit regressions`);
  }
  for (const path of [
    "crates/meerkat-rpc/src/session_runtime.rs",
    "crates/meerkat-rpc/tests/configured_turn_limit.rs",
  ]) {
    assert.deepEqual(limitNames(planFor([path])), ["rpc-configured-turn-limit"], `${path} runs the RPC limit regression`);
  }
  for (const path of ["crates/meerkat-openai/src/lib.rs", "docs/index.mdx"]) {
    assert.deepEqual(limitNames(planFor([path])), [], `${path} does not add limit regression lanes`);
  }
  // The gpt-live replays: a public Live path package or a fixture change
  // runs exactly the replay target with its feature.
  const replay = planFor(["crates/meerkat-openai/src/public_live.rs"]);
  assert.deepEqual(names(replay), ["meerkat-integration-tests"]);
  assert.equal(replay.integration_suites[0].name, "gpt-live-replay");
  assert.equal(replay.integration_suites[0].package_flags, "-p meerkat-integration-tests --features gpt-live-replay");
  assert.equal(replay.integration_suites[0].test_flags, "--test gpt_live_replay");
  const fixture = planFor(["tests/integration/fixtures/gpt_live_replay/s104.provider-stream.jsonl"]);
  assert.deepEqual(names(fixture), ["meerkat-integration-tests"], "a fixture-only change runs the replays");
  // Authorization's native model/tool loops and ordinary cost controls are
  // integration binaries, so its default-feature unit row cannot run them.
  for (const path of [
    "crates/meerkat-authorization/src/grant_policy.rs",
    "crates/meerkat-authorization/tests/native_governed_loop.rs",
    "crates/meerkat-authorization/tests/native_cost.rs",
    "crates/meerkat-authorization-contracts/src/grant.rs",
    "crates/meerkat-core/src/agent/state.rs",
    "crates/meerkat-runtime/src/store/execution_custody.rs",
    "crates/meerkat/src/session_factory.rs",
    "crates/meerkat-tools/src/lib.rs",
    "crates/meerkat-llm-core/src/lib.rs",
    "crates/meerkat-anthropic/src/lib.rs",
    "crates/meerkat-auth-core/src/lib.rs",
    "crates/meerkat-models/src/lib.rs",
    "crates/meerkat-machine-schema/src/lib.rs",
    "crates/meerkat-machine-dsl/src/lib.rs",
    "crates/meerkat-machine-dsl-core/src/lib.rs",
    "crates/meerkat-machine-derive/src/lib.rs",
    "crates/meerkat-machine-kernels/src/lib.rs",
  ]) {
    const authorization = planFor([path]);
    const selected = authorization.integration_suites.filter((suite) => suite.packages[0] === "meerkat-authorization");
    assert.equal(selected.length, 1, `${path} selects exactly one native authorization suite`);
    assert.equal(
      selected[0].package_flags,
      testRowFlags("-p meerkat-authorization"),
      "ordinary native fixtures keep default features (plus the crate's test features) and ignored acceptance opt-in",
    );
  }
  const authorizationGithub = run(["--format", "github", "--", "crates/meerkat-authorization/tests/native_governed_loop.rs"]);
  assert.equal(authorizationGithub.status, 0, authorizationGithub.stderr);
  const authorizationLines = Object.fromEntries(authorizationGithub.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  // The suite, then the push's whole-checkout reader row (xtask's
  // machine-authority contracts, which the closure-tests rows do not build).
  assert.equal(authorizationLines.integration_count, "2");
  assert.deepEqual(JSON.parse(authorizationLines.integration_matrix).include.map((row) => row.packages), [
    testRowFlags("-p meerkat-authorization"),
    "-p xtask --features machine-authority",
  ]);
  // xtask's integration tests pin the workflows: an xtask change or a
  // workflow-only edit (a plan with no Rust change) runs them, with the
  // feature its machines_contracts target requires.
  const xtask = planFor(["crates/xtask/src/machines.rs"]);
  assert.deepEqual(names(xtask), ["xtask"]);
  assert.equal(xtask.integration_suites[0].package_flags, "-p xtask --features machine-authority");
  const workflow = planFor([".github/workflows/nightly.yml"]);
  assert.equal(workflow.rust_changed, false);
  assert.deepEqual(names(workflow), ["xtask"], "a workflow-only edit runs the xtask workflow pins");
  // buildbuddy_static_lanes reads the SDK manifests and generated types.
  for (const path of ["sdks/web/package.json", "sdks/typescript/src/generated/types.ts", "sdks/python/meerkat/generated/types.py"]) {
    assert.ok(names(planFor([path])).includes("xtask"), `${path} runs the xtask integration suite`);
  }
  const github = run(["--format", "github", "--", "crates/meerkat-runtime/src/lib.rs"]);
  assert.equal(github.status, 0, github.stderr);
  const lines = Object.fromEntries(github.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  // The suites, then the push's whole-checkout reader row.
  const allRows = JSON.parse(lines.integration_matrix).include;
  assert.equal(Number(lines.integration_count), 7);
  assert.deepEqual(allRows.slice(6).map((row) => row.name), ["reader xtask:test:machines_contracts"]);
  const rows = allRows.slice(0, 6);
  assert.deepEqual(rows.map((row) => row.packages.split(" --features")[0]), [
    "-p meerkat-runtime",
    "-p meerkat-machine-codegen",
    "-p meerkat",
    "-p meerkat",
    "-p meerkat-integration-tests",
    "-p meerkat-authorization",
  ]);
  assert.equal(rows[3].packages, testRowFlags("-p meerkat --features session-store,local-authorization,mcp"));
  assert.equal(rows[4].packages, "-p meerkat-integration-tests --features gpt-live-replay");
  assert.deepEqual(rows.map((row) => row.tests), [
    undefined,
    undefined,
    "--test cold_restart_resume_after_compaction --test cold_restart_resume --test compaction_context_window --test persistence_contract --test storage_provider_seam --test brain_swap_surface_parity",
    "--test governed_realm",
    "--test gpt_live_replay",
    undefined,
  ]);
  // A docs edit selects no suite: its integration rows are its reader rows
  // (rkat's doc-example test runs in the push's closure-tests rows).
  const docsGithub = run(["--format", "github", "--", "docs/index.mdx"]);
  const docsLines = Object.fromEntries(docsGithub.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  assert.equal(docsLines.integration_count, "2");
  assert.deepEqual(JSON.parse(docsLines.integration_matrix).include.map((row) => row.name), [
    "reader xtask:package",
    "reader xtask:test:machines_contracts",
  ]);
  // With neither, the matrix keeps its placeholder.
  const noneGithub = run(["--format", "github", "--event", "pull_request", "--", "LICENSE-MIT"]);
  const noneLines = Object.fromEntries(noneGithub.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  assert.equal(noneLines.integration_count, "0");
  assert.deepEqual(JSON.parse(noneLines.integration_matrix).include, [{ name: "none", packages: "" }]);
}

// A reader row can build meerkat-meta's whole library test. A push that
// changes only a file Meta's library tests read (the Console's Vite
// configuration) plans no Rust lane: the integration job runs "reader
// meta:lib" and no main-unit row builds that library. Main push 46356936382
// was such a push, and the row's runner was lost 82 minutes into the job's
// test step, without a log. So the integration job gives a row whose
// packages name meerkat-meta what the unit jobs give one: swap before the
// build, the unit job's build-job count (one job on a hosted runner; the
// next block), and the memory readings after it, selected by the same
// condition, which the planner's row meets. (A row that builds Meta's
// library only as a dependency of another package is not selected, here or
// in the unit jobs.)
if (section()) {
  const ciWorkflow = readFileSync(resolve(root, ".github/workflows/ci.yml"), "utf8");
  const github = run(["--format", "github", "--event", "push", "--", "meta/console/vite.config.ts"]);
  assert.equal(github.status, 0, github.stderr);
  const lines = Object.fromEntries(github.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  const readers = JSON.parse(lines.integration_matrix).include.filter((row) => row.name.startsWith("reader meta:lib"));
  // The row runs the tests that read the file, in the part of the library
  // test binary that holds them (the next block).
  assert.deepEqual(
    readers.map((row) => [row.packages.split(" ").slice(0, 2).join(" "), row.tests.split(" ")[0]]),
    [["-p meerkat-meta", "--lib"]],
    "a push that changes only the Console's Vite configuration runs Meta's library target as a reader row of the integration job",
  );
  assert.equal(lines.main_unit_shard_count, "0", "and plans no main-unit row that builds that library");
  // A pull request plans no such row: its readers that compile meerkat-mob
  // are left to the push, so the job's shorter pull-request limit never
  // meets the one build job.
  const pullRequest = run(["--format", "github", "--event", "pull_request", "--", "meta/console/vite.config.ts"]);
  assert.equal(pullRequest.status, 0, pullRequest.stderr);
  const pullRequestLines = Object.fromEntries(pullRequest.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  assert.equal(pullRequestLines.integration_count, "0", "a pull request with the same change runs no integration row");
  assert.match(pullRequestLines.deferred_to_push, /reader rows [^;]*\bmeta:lib\b/, "and names the reader row it left to the push");
  const selects = "contains(matrix.packages, '-p meerkat-meta')";
  assert.ok(readers[0].packages.includes("-p meerkat-meta"), "the reader row meets the Meta rows' condition");
  const stepOf = (job, name) => {
    const lines = jobLines(ciWorkflow, job);
    const start = lines.indexOf(`      - name: ${name}`);
    assert.ok(start >= 0, `${job} has the step "${name}"`);
    let end = start + 1;
    while (end < lines.length && !lines[end].startsWith("      - name: ")) end += 1;
    return lines.slice(start + 1, end);
  };
  const swap = "Show the runner's size and add swap (meerkat-meta rows)";
  assert.deepEqual(stepOf("integration", swap), stepOf("unit", swap), "the integration job adds swap for a row whose packages name meerkat-meta with the unit job's step");
  assert.ok(stepOf("integration", swap).includes(`        if: \${{ ${selects} }}`), "selected by the Meta rows' condition");
  assert.deepEqual(
    stepOf("integration", "Show memory after the tests (meerkat-meta rows)"),
    stepOf("unit", "Show memory after the unit tests (meerkat-meta rows)"),
    "the integration job shows memory after such a row with the unit job's step",
  );
  const tests = stepOf("integration", "Integration tests (tests/*.rs binaries of the suite package, its named targets, or a reader row's targets)");
  assert.ok(tests.includes(`          META_ROW: \${{ ${selects} }}`), "the integration job's test step knows a row whose packages name meerkat-meta");
  // Such a row's build-job count is the unit job's, by the unit job's rule
  // in the unit job's text (the next block says what the rule gives).
  const rule = metaRowRule(tests);
  assert.ok(rule.start >= 0, "and gives it a build-job count");
  assert.deepEqual(rule.lines, metaRowRule(stepOf("unit", "Unit tests (changed packages, lib and bin targets)")).lines, "the unit job's, by the unit job's rule");
  assert.ok(rule.start < tests.findIndex((line) => line.includes("./scripts/repo-cargo nextest run ")), "before the build starts");
  // The steps sit around the test step in the unit job's order.
  const names = jobLines(ciWorkflow, "integration").filter((line) => line.startsWith("      - name: ")).map((line) => line.slice("      - name: ".length));
  assert.deepEqual(
    names.slice(names.indexOf(swap)),
    [
      swap,
      "Integration tests (tests/*.rs binaries of the suite package, its named targets, or a reader row's targets)",
      "Show memory after the tests (meerkat-meta rows)",
      "Upload sccache server log",
    ],
    "swap, the tests, the memory readings, then the diagnostics upload",
  );
}

// A row of meerkat-meta's own gets a build-job count in seven steps: the
// Clippy jobs' lint step, the three unit jobs' test step, the integration
// job's test step and the closure check's step. Every one takes it from the
// runner's memory, with one rule in one text: the rule reads MemTotal from
// the file the step's MEMINFO names (/proc/meminfo) and gives the row one
// build job below 48 GiB, so that on a hosted runner (15 GiB) meerkat-meta's
// library and its library test target still build one after the other;
// eight from 48 GiB on; and one when it cannot read the memory. No line of
// the workflow outside the seven rules names a build-job count.
// The Clippy jobs' step and the closure check's are run over stubs in their
// own blocks above. The unit jobs' and the integration job's are run here,
// each with a stub scripts/repo-cargo that prints the job count it was given
// before its arguments, and with the two helper scripts printing nothing, as
// they do for a row that needs neither. A row the step selects prints its
// count and the memory it read, then runs nextest with that count; any other
// row keeps Cargo's own job count; the nextest command is the same on every
// runner.
if (section()) {
  const ciWorkflow = readFileSync(resolve(root, ".github/workflows/ci.yml"), "utf8");
  const lint = "Clippy (changed packages, the shard's targets, all features)";
  const mainUnitTests = "Unit tests (workspace shard, lib and bin targets)";
  const archive = ciWorkflow.split("cargo-nextest nextest run --archive-file")[1].split("\n\n")[0];
  assert.match(archive, /--no-tests=fail --no-fail-fast --status-level fail --final-status-level fail$/);
  assert.doesNotMatch(archive, /EMPTY_UNITS/);
  const unitRow = { PACKAGES: "-p a", TARGETS: "--lib --bins", MIN_STACK: "", PARTITION: "", FILTER: "", KNOWN_REDS: "", KNOWN_RED_COUNT: "" };
  const unitCommand = "nextest run -p a --lib --bins --profile ci-pr --no-tests=fail --no-fail-fast --status-level fail --final-status-level fail";
  const steps = [
    { job: "clippy", name: lint },
    { job: "clippy-rest", name: lint },
    { job: "unit", name: "Unit tests (changed packages, lib and bin targets)", row: unitRow, command: unitCommand },
    { job: "main-unit", name: mainUnitTests, row: unitRow, command: unitCommand },
    { job: "main-unit-rest", name: mainUnitTests, row: unitRow, command: unitCommand },
    {
      job: "integration",
      name: "Integration tests (tests/*.rs binaries of the suite package, its named targets, or a reader row's targets)",
      row: { PACKAGES: "-p a", TESTS: "--lib", TRANSITION_EXCLUSIVITY_MODE: "" },
      command: "nextest run -p a --lib --profile ci-pr --no-tests=fail --no-fail-fast --status-level slow --final-status-level slow",
    },
    { job: "closure-check", name: "Check the reverse-dependency closure" },
  ].map((step) => ({ ...step, lines: stepLines(ciWorkflow, step.job, step.name) }));
  const reference = metaRowRule(steps[0].lines);
  assert.ok(reference.start >= 0, "the clippy job's lint step gives a row of meerkat-meta a build-job count");
  for (const { job, lines } of steps) {
    const script = lines.indexOf("        run: |");
    assert.ok(script >= 0, `${job}: the step runs a script`);
    assert.ok(
      lines.slice(0, script).includes("          MEMINFO: /proc/meminfo"),
      `${job}: the step reads the runner's memory from /proc/meminfo`,
    );
    const rule = metaRowRule(lines);
    assert.deepEqual(
      rule.lines,
      reference.lines,
      `${job}: a row of meerkat-meta gets its build jobs from the runner's memory, by the clippy job's rule in the clippy job's text`,
    );
    const cargo = lines.findIndex((line) => line.includes("./scripts/repo-cargo "));
    assert.ok(rule.start > script && rule.start < cargo, `${job}: the rule stands in the step's script, before its first Cargo command`);
  }
  assert.equal(
    ciWorkflow.split("\n").filter((line) => !line.trim().startsWith("#") && line.includes("CARGO_BUILD_JOBS")).length,
    steps.length * reference.lines.filter((line) => line.includes("CARGO_BUILD_JOBS")).length,
    "no line of ci.yml outside the seven rules names a build-job count",
  );
  const scratch = mkdtempSync(join(tmpdir(), "meta-row-steps-"));
  try {
    mkdirSync(join(scratch, "scripts"));
    const stub = (name, script) => writeFileSync(join(scratch, "scripts", name), `#!/usr/bin/env bash\n${script}\n`, { mode: 0o755 });
    assert.equal(spawnSync("git", ["init", "-q", scratch]).status, 0);
    symlinkSync(resolve(here, "ci-verify-row-binaries.mjs"), join(scratch, "scripts/ci-verify-row-binaries.mjs"));
    symlinkSync(resolve(here, "ci-connect-composition.sh"), join(scratch, "scripts/ci-connect-composition.sh"));
    stub("repo-cargo", [
      'if [[ $2 == list ]]; then echo "$INVENTORY"; exit 0; fi',
      'echo "${CARGO_BUILD_JOBS:+CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS} }$*"',
      'if [[ " $* " == *" --no-run "* ]]; then exit "${BUILD_RC:-0}"; fi',
      'if [[ " $* " == *" --test mobkit_setup_member "* ]]; then exit "${COMPOSITION_RC:-0}"; fi',
      'exit "${RUN_RC:-0}"',
    ].join("\n"));
    // Each prints a path for a row that needs it, and nothing for any other.
    stub("mcp-test-server-fixture", "exit 0");
    stub("connect-test-python", "exit 0");
    const meminfo = (name, kib) => {
      const path = join(scratch, name);
      writeFileSync(path, `MemTotal:       ${kib} kB\nMemFree:          1234 kB\n`);
      return path;
    };
    const gib = 1024 * 1024;
    const memories = [
      ["a hosted runner's 15.6 GiB", meminfo("hosted", 16379872), 1, "16379872"],
      ["a runner of 117.9 GiB", meminfo("large", 123633908), 8, "123633908"],
      ["exactly 48 GiB", meminfo("at", 48 * gib), 8, String(48 * gib)],
      ["one KiB under 48 GiB", meminfo("under", 48 * gib - 1), 1, String(48 * gib - 1)],
      ["a memory file that is not there", join(scratch, "absent"), 1, "not read"],
    ];
    // The caller's own settings, if it has any, are not the step's.
    const callerEnv = { ...process.env };
    for (const name of ["CARGO_BUILD_JOBS", "MEMINFO", "META_ROW"]) delete callerEnv[name];
    for (const { job, lines, row, command } of steps.filter((step) => step.row)) {
      const body = [];
      for (const line of lines.slice(lines.indexOf("        run: |") + 1)) {
        if (!line.startsWith("          ")) break;
        body.push(line.slice(10));
      }
      if (row === unitRow) {
        assert.ok(lines.includes("          EMPTY_UNITS: ${{ matrix.empty_units }}"));
        const id = "meta-store-conformance";
        const empty = (overrides) => spawnSync("bash", ["-c", body.join("\n")], {
          cwd: scratch,
          encoding: "utf8",
          env: {
            ...callerEnv, ...row, META_ROW: "false", RUNNER_TEMP: scratch,
            PACKAGES: "-p " + id, TARGETS: "--lib", EMPTY_UNITS: id, RUN_RC: "4",
            INVENTORY: JSON.stringify({ "rust-suites": { [id]: { status: "listed", testcases: {} } } }),
            ...overrides,
          },
        });
        if (job !== "unit") {
          assert.ok(lines.includes("          COMPOSITION_TESTS: ${{ matrix.composition_tests }}"));
          const pair = (overrides) => empty({
            PACKAGES: "-p meerkat-connect --features console", TARGETS: "--lib --bins", EMPTY_UNITS: "",
            FILTER: "not test(=flaky)", COMPOSITION_TESTS: "--test mobkit_setup_member", RUN_RC: "0",
            ...overrides,
          });
          const success = pair({});
          assert.equal(success.status, 0, success.stderr);
          const prefix = "nextest run -p meerkat-connect --features console";
          assert.deepEqual(success.stdout.trim().split("\n"), [
            prefix + " --lib --bins --test mobkit_setup_member --profile ci-pr --no-run",
            prefix + " --test mobkit_setup_member --profile ci-pr --no-tests=fail --no-fail-fast --status-level slow --final-status-level slow",
            prefix + " --lib --bins --profile ci-pr -E not test(=flaky) --no-tests=fail --no-fail-fast --status-level fail --final-status-level fail",
          ]);
          assert.equal(pair({ BUILD_RC: "101" }).status, 101);
          for (const code of [4, 100]) {
            assert.equal(pair({ RUN_RC: String(code) }).status, code);
            const red = pair({ COMPOSITION_RC: String(code) });
            assert.equal(red.status, code);
            assert.equal(red.stdout.trim().split("\n").length, 3, "unit tests still ran");
          }
        }
        const planned = empty({});
        assert.equal(planned.status, 0, planned.stderr);
        assert.match(planned.stdout, /::notice::0 selected by plan .*meta-store-conformance/);
        assert.equal(empty({ EMPTY_UNITS: "" }).status, 4, "an unplanned zero fails");
        assert.equal(empty({ FILTER: "test(foo)" }).status, 4, "a filtered zero fails");
        assert.equal(empty({ RUN_RC: "100" }).status, 100, "test failure survives");
        assert.notEqual(empty({ INVENTORY: "{}" }).status, 0, "a missing inventory fails");
        console.log(`${job} fixture: unplanned zero failed (4), test failure preserved (100), ${planned.stdout.trim().split("\n").at(-1)}`);
      }
      const output = (metaRow, memory) => {
        const result = spawnSync("bash", ["-c", body.join("\n")], {
          cwd: scratch,
          encoding: "utf8",
          env: { ...callerEnv, RUNNER_TEMP: scratch, ...row, META_ROW: String(metaRow), MEMINFO: memory },
        });
        assert.equal(result.status, 0, `${job}: the step failed: ${result.stderr}`);
        return result.stdout.trim().split("\n");
      };
      for (const [label, memory, jobs, read] of memories) {
        assert.deepEqual(
          output(true, memory),
          [`meerkat-meta row: ${jobs} build job(s), by the runner's memory (${read} KiB)`, `CARGO_BUILD_JOBS=${jobs} ${command}`],
          `${job}: a row of meerkat-meta, on ${label}, builds with ${jobs} build job${jobs === 1 ? "" : "s"}`,
        );
        assert.deepEqual(output(false, memory), [command], `${job}: any other row, on ${label}, keeps Cargo's own job count`);
      }
    }
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

// The step after a Meta row's tests, or its lint, prints the most memory the
// row held, from the vmstat log its swap step started: "Most memory in use:
// X GiB of Y GiB", on every runner. Above 14 GiB it also warns, on a runner
// with less than 48 GiB only. 14 GiB is a hosted runner's figure (15 GiB of
// memory, the size on which such rows were lost), and the warning's advice
// is to add a unit part. From 48 GiB on the row builds with eight jobs (the
// block above) and holds more by design: 19.51 GiB when the build of a part
// 1 row was measured with eight. There the line is printed and no warning.
// The six copies of the step's reading are run here, each with the runner's
// memory file and the vmstat log replaced by files of this test's own.
if (section()) {
  const ciWorkflow = readFileSync(resolve(root, ".github/workflows/ci.yml"), "utf8");
  const afterLint = "Show memory after the lint (meerkat-meta rows)";
  const afterUnitTests = "Show memory after the unit tests (meerkat-meta rows)";
  const steps = [
    ["clippy", afterLint],
    ["clippy-rest", afterLint],
    ["unit", afterUnitTests],
    ["main-unit", afterUnitTests],
    ["main-unit-rest", afterUnitTests],
    ["integration", "Show memory after the tests (meerkat-meta rows)"],
  ];
  const scratch = mkdtempSync(join(tmpdir(), "meta-row-memory-"));
  try {
    // Sizes in KiB, as /proc/meminfo and vmstat give them.
    const gib = 1024 * 1024;
    const file = (name, text) => {
      const path = join(scratch, name);
      writeFileSync(path, text);
      return path;
    };
    const meminfo = (name, total) => file(name, `MemTotal:       ${total} kB\nMemFree:          1234 kB\n`);
    // A vmstat log of two samples on a runner of `total`: 4 GiB in use, then
    // `peak` in use with `swap` of it in swap. In use is the runner's memory
    // less what is free, in buffers and in the cache, plus what is in swap.
    const vmstat = (name, total, peak, swap) => {
      const sample = (used, swpd) =>
        ` 1  0 ${swpd} ${total - 400000 - used + swpd} 100000 300000    0    0     0     0    0    0  0  0 100  0  0  0 2026-12-08 18:02:45`;
      return file(
        name,
        [
          "procs -----------memory---------- ---swap-- -----io---- -system-- -------cpu------- -----timestamp-----",
          " r  b   swpd   free   buff  cache   si   so    bi    bo   in   cs us sy id wa st gu                 UTC",
          sample(4 * gib, 0),
          sample(peak, swap),
          "",
        ].join("\n"),
      );
    };
    const hosted = 16379872;
    const large = 123633908;
    const cases = [
      ["a hosted runner's 15.6 GiB with 15 GiB in use", hosted, 15 * gib, 0, true],
      ["a hosted runner's 15.6 GiB with 15.5 GiB in use, 1 GiB of it in swap", hosted, 15.5 * gib, gib, true],
      ["a hosted runner's 15.6 GiB with 13 GiB in use", hosted, 13 * gib, 0, false],
      ["a runner of 117.9 GiB with 19.51 GiB in use", large, 20457718, 0, false],
      ["a runner of 117.9 GiB with 100 GiB in use", large, 100 * gib, 0, false],
      ["exactly 48 GiB with 20 GiB in use", 48 * gib, 20 * gib, 0, false],
      ["one KiB under 48 GiB with 20 GiB in use", 48 * gib - 1, 20 * gib, 0, true],
    ].map(([label, total, peak, swap, warns], index) => ({
      label,
      warns,
      memory: meminfo(`meminfo-${index}`, total),
      log: vmstat(`vmstat-${index}`, total, peak, swap),
      reading: `Most memory in use: ${(peak / gib).toFixed(2)} GiB of ${(total / gib).toFixed(2)} GiB (free, buffers and cache left out, swap added).`,
      warning:
        `::warning title=Meta row memory::${(peak / gib).toFixed(2)} GiB in use at the peak, above 14 GiB on a runner of ${(total / gib).toFixed(2)} GiB: ` +
        "a compile of meerkat-meta grows with the crate; for a unit row add a part (UNIT_SPLIT_PACKAGES) before a row is lost",
    }));
    const noTotal = file("meminfo-none", "MemFree:          1234 kB\n");
    const noSamples = file("vmstat-none", "");
    for (const [job, name] of steps) {
      const lines = stepLines(ciWorkflow, job, name);
      const start = lines.indexOf(`            awk -v total="$(awk '/^MemTotal:/ { print $2 }' /proc/meminfo)" '`);
      assert.ok(start >= 0, `${job}: the step reads the runner's memory from /proc/meminfo for its reading of the vmstat log`);
      const end = lines.indexOf(`            ' "\${vmstat_log}"`, start);
      assert.ok(end > start, `${job}: the reading is one awk program over the vmstat log`);
      const reading = lines.slice(start, end + 1).map((line) => line.slice(12)).join("\n");
      assert.equal(reading.split("/proc/meminfo").length, 2, `${job}: the reading names /proc/meminfo once`);
      const output = (memory, log) => {
        const result = spawnSync("bash", ["-c", `set -euo pipefail\nvmstat_log='${log}'\n${reading.replace("/proc/meminfo", `'${memory}'`)}`], {
          cwd: scratch,
          encoding: "utf8",
        });
        assert.equal(result.status, 0, `${job}: the reading failed: ${result.stderr}`);
        return result.stdout.split("\n").filter((line) => line !== "");
      };
      for (const { label, warns, memory, log, reading: line, warning } of cases) {
        assert.deepEqual(
          output(memory, log),
          warns ? [line, warning] : [line],
          `${job}: on ${label}, the step prints the reading ${warns ? "and the warning" : "and no warning"}`,
        );
      }
      assert.deepEqual(output(noTotal, cases[0].log), [], `${job}: a memory file without a MemTotal line gives no reading`);
      assert.deepEqual(output(cases[0].memory, noSamples), [], `${job}: a vmstat log without a sample gives no reading`);
    }
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

// A reader row of a package whose library test binary compiles in parts
// (UNIT_SPLIT_PACKAGES) builds the part that holds its tests, never the
// whole binary: the row adds the split feature and the part's feature, as
// the unit rows of that package do. The part is read from the reader
// inventory's sources (the module each file stands for) and the part list.
// A reader with no named tests becomes the unit lane's own part rows.
if (section()) {
  const split = UNIT_SPLIT_PACKAGES.find((entry) => entry.package === "meerkat-meta");
  const list = unitPartList(split);
  const partFlags = (part) => `-p meerkat-meta --features ${split.split},${split.part}${part}`;
  const named = (names) => `--lib -E test(/(^|::)(${names.join("|")})$/)`;
  const buildsLibrary = (row) => row.packages[0] === "meerkat-meta" && row.test_flags.split(" ").includes("--lib");
  const libraryRows = (plan) => plan.reader_rows.filter(buildsLibrary).map((row) => [row.name, row.package_flags, row.test_flags]);
  const push = (paths) => planFor(paths, ["--event", "push"]);
  // The module of a source holds a listed module of one part.
  const vite = push(["meta/console/vite.config.ts"]);
  assert.deepEqual(
    libraryRows(vite),
    [["reader meta:lib part 1 of 3", partFlags(1), named(["writes_the_console_sandbox_sources_over_stale_copies"])]],
    "the Console's Vite configuration is read by a test of part 1: the reader row builds part 1",
  );
  assert.deepEqual(vite.reader_whole_library, [], "and no row of that plan builds the whole library test binary");
  assert.deepEqual(
    libraryRows(push(["meta/tests/memory-evals/prompts/hygienist-v0.md"])),
    [["reader meta:lib part 3 of 3", partFlags(3), named(["embedded_prompt_matches_calibration_bundle"])]],
    "a reader whose source holds a module of part 3 builds part 3",
  );
  // A test module under an attribute over several lines is a listed module
  // like any other: the steward's reader builds the part of the steward's
  // tests. (A source with no listed module at, under or over it builds part
  // 1: see the placement of such a file below.)
  const stewardPart = Object.entries(list.modules).find(([, modules]) => modules.includes("memory::steward::tests"))?.[0];
  assert.ok(stewardPart, "fixture: memory::steward::tests is a listed module");
  assert.deepEqual(
    libraryRows(push(["meta/tests/memory-evals/prompts/steward-v0.md"])),
    [[`reader meta:lib part ${stewardPart} of 3`, partFlags(stewardPart), named(["embedded_prompt_matches_calibration_bundle"])]],
    "a reader whose source holds one listed module builds that module's part",
  );
  // Readers of several parts are one row per part, each with the tests of
  // the entries placed there: no row names a test its part compiles out.
  assert.deepEqual(
    libraryRows(push(["meta/console/vite.config.ts", "meta/tests/memory-evals/profiles/distiller-v0.toml", "meta/tests/memory-evals/prompts/hygienist-v0.md"])),
    [
      ["reader meta:lib part 1 of 3", partFlags(1), named(["writes_the_console_sandbox_sources_over_stale_copies"])],
      ["reader meta:lib part 2 of 3", partFlags(2), named(["external_profile_loads_from_evals_layout"])],
      ["reader meta:lib part 3 of 3", partFlags(3), named(["embedded_prompt_matches_calibration_bundle"])],
    ],
    "one row per part, each with its own entries' tests",
  );
  // A reader with no named tests (library code every test can reach) needs
  // its whole target: the unit lane's own part rows, the bins in the first
  // part and each later part's own modules.
  const skill = push(["meta/.claude/skills/meerkat-meta/SKILL.md"]);
  assert.deepEqual(
    libraryRows(skill),
    Array.from({ length: split.parts }, (_, index) => [
      `reader meta:package part ${index + 1} of ${split.parts}`,
      partFlags(index + 1),
      index === 0 ? "--lib --bins" : `--lib -E test(/^(${list.modules[String(index + 1)].join("|")})::/)`,
    ]),
    "a reader in Meta's library code runs the library's tests as the unit lane's part rows",
  );
  assert.deepEqual(skill.reader_whole_library, []);
  for (const plan of [vite, skill]) {
    for (const row of plan.reader_rows.filter(buildsLibrary)) {
      assert.ok(row.package_flags.includes(split.split), `${row.name} does not compile the whole library test binary`);
      assert.ok(!/\s/.test(row.test_flags.split(" -E ")[1] ?? ""), `${row.name}: the integration job splits the row's tests at spaces, and its filter holds none`);
    }
  }

  // Every reader entry of a split package's library is placed in parts. An
  // entry whose source lies outside the library's source directory cannot
  // be placed: its row keeps the whole binary, and the plan names it
  // (reader_whole_library, also in the plan's summary line). The count over
  // the real inventory is pinned here, so an entry that cannot be placed
  // shows in the change that adds it.
  const inventory = loadNonRustReaders();
  const meta = WORKSPACE_BY_NAME.get("meerkat-meta");
  const rowsFor = (selection, entries) => {
    const result = { main_unit_shards: [], unit_packages: [], unit_shards: [], integration_suites: [] };
    const rows = readerRows({
      selections: [selection],
      result,
      byName: WORKSPACE_BY_NAME,
      heavyChain: new Set(),
      deferToPush: false,
      deferred: { reader_rows: [] },
      compiledInDocs: new Set(),
      unified: new Map([["meerkat-meta", new Set()]]),
      entries,
    });
    return { rows: rows.map((row) => `${row.package_flags} | ${row.test_flags}`), whole: result.reader_whole_library };
  };
  const census = { entries: 0, whole: [], parts: {} };
  for (const entry of inventory.entries) {
    if (entry.package !== split.package || entry.target !== "lib" || entry.path === "./") continue;
    census.entries += 1;
    const selection = { package: entry.package, target: entry.target, scope: entry.scope, tests: entry.tests, features: entry.features, paths: [entry.path], reads: [entry.path] };
    const { rows, whole } = rowsFor(selection, inventory.entries);
    census.whole.push(...whole);
    assert.ok(rows.length > 0, `${entry.path}: the reader plans a row`);
    for (const row of rows) {
      const part = row.match(/--features \S*unit-part-(\d+)/)?.[1] ?? "whole";
      census.parts[part] = (census.parts[part] ?? 0) + 1;
    }
    const placed = readerLibraryParts(split, meta, entry.sources);
    assert.ok(placed.parts, `${entry.path}: its sources are placed in parts`);
    if (entry.tests !== null && entry.scope === "target") {
      assert.equal(rows.length, placed.parts.length, `${entry.path}: one row per part that holds its sources`);
    }
  }
  assert.ok(census.entries >= 13, `the inventory lists Meta's library readers (${census.entries})`);
  assert.deepEqual(census.whole, [], "no reader entry of Meta's library keeps the whole library test binary");
  assert.equal(census.parts.whole ?? 0, 0, "reader rows of Meta's library that build the whole binary: 0");
  // The fallback, on an entry the real inventory does not hold.
  const outside = "meta/crates/meerkat-meta/tests/outside_reader.rs";
  const unplaced = rowsFor(
    { package: "meerkat-meta", target: "lib", scope: "target", tests: ["reads_a_file"], features: [], paths: ["meta/x.txt"], reads: ["meta/x.txt"] },
    [{ path: "meta/x.txt", package: "meerkat-meta", target: "lib", scope: "target", tests: ["reads_a_file"], features: [], sources: [outside] }],
  );
  assert.deepEqual(unplaced.rows, ["-p meerkat-meta | --lib -E test(/(^|::)(reads_a_file)$/)"], "a source outside the library's sources keeps the whole binary");
  assert.deepEqual(unplaced.whole, [`meta:lib (${outside} is outside meta/crates/meerkat-meta/src)`], "and the plan names the row and the source");
  assert.deepEqual(readerLibraryParts(split, meta, [outside]), { whole: `${outside} is outside meta/crates/meerkat-meta/src` });
  // A selection whose entries are not known is not guessed at.
  const unknown = rowsFor(
    { package: "meerkat-meta", target: "lib", scope: "target", tests: ["reads_a_file"], features: [], paths: ["meta/x.txt"], reads: ["meta/x.txt"] },
    [],
  );
  assert.deepEqual(unknown.rows, ["-p meerkat-meta | --lib -E test(/(^|::)(reads_a_file)$/)"]);
  assert.deepEqual(unknown.whole, ["meta:lib (no inventory entry names the test reads_a_file)"]);
  // The module a source stands for: src/a/b.rs and src/a/b/mod.rs are a::b,
  // and a listed module over the file gates all of it.
  const some = Object.entries(list.modules).map(([part, modules]) => [Number(part), modules.find((module) => module.includes("::"))]);
  for (const [part, module] of some) {
    const words = module.split("::");
    const file = `meta/crates/meerkat-meta/src/${words.slice(0, -1).join("/")}`;
    assert.deepEqual(readerLibraryParts(split, meta, [`${file}.rs`]).parts.includes(part), true, `${file}.rs holds ${module} of part ${part}`);
    assert.deepEqual(readerLibraryParts(split, meta, [`${file}/mod.rs`]).parts.includes(part), true, `${file}/mod.rs holds ${module} of part ${part}`);
    assert.deepEqual(readerLibraryParts(split, meta, [`meta/crates/meerkat-meta/src/${words.join("/")}/inner.rs`]).parts, [part], `a file under ${module} is of part ${part}`);
  }
  assert.deepEqual(
    readerLibraryParts(split, meta, ["meta/crates/meerkat-meta/src/lib.rs"]).parts,
    Array.from({ length: split.parts }, (_, index) => index + 1),
    "the library's root file holds every part",
  );
  // A module declared elsewhere with #[path] is listed under the module that
  // declares it and keeps its file's name: a source with no listed module at,
  // under or over the module its path stands for takes the part of a listed
  // module that carries the file's name. (The reader guard checks the real
  // inventory's rows of this kind against the gates.)
  const everyListed = Object.entries(list.modules).flatMap(([part, modules]) => modules.map((module) => [Number(part), module]));
  const elsewhere = everyListed.find(([, module]) => {
    const leaf = module.split("::").at(-1);
    return (
      module.includes("::") &&
      !everyListed.some(([, other]) => other === leaf || other.startsWith(`${leaf}::`)) &&
      new Set(everyListed.filter(([, other]) => other.split("::").includes(leaf)).map(([part]) => part)).size === 1
    );
  });
  assert.ok(elsewhere, "fixture: a listed module whose own name is no top-level module and is of one part");
  assert.deepEqual(
    readerLibraryParts(split, meta, [`meta/crates/meerkat-meta/src/${elsewhere[1].split("::").at(-1)}.rs`]).parts,
    [elsewhere[0]],
    `a top-level file named after ${elsewhere[1]} is of part ${elsewhere[0]}`,
  );
  assert.deepEqual(
    readerLibraryParts(split, meta, ["meta/crates/meerkat-meta/src/no_listed_module_has_this_name.rs"]).parts,
    [1],
    "a source no listed module is at, under, over or named after builds part 1",
  );

  // An inventory entry may state its parts, where the planner's reading of
  // its sources' paths would not find its tests: a source that is the parent
  // of gated modules of several parts is read as holding all of them. The
  // stated parts replace that reading (the reader guard checks them like
  // any other placement).
  const parent = "meta/crates/meerkat-meta/src/lib.rs";
  const statedSelection = { package: "meerkat-meta", target: "lib", scope: "target", tests: ["reads_a_file"], features: [], paths: ["meta/x.txt"], reads: ["meta/x.txt"] };
  const entryWith = (parts) => [{ path: "meta/x.txt", package: "meerkat-meta", target: "lib", scope: "target", tests: ["reads_a_file"], features: [], sources: [parent], parts }];
  assert.deepEqual(
    rowsFor(statedSelection, entryWith(null)).rows,
    Array.from({ length: split.parts }, (_, index) => `${partFlags(index + 1)} | ${named(["reads_a_file"])}`),
    "by its path, the library's root file is placed in every part",
  );
  assert.deepEqual(
    rowsFor(statedSelection, entryWith([2])).rows,
    [`${partFlags(2)} | ${named(["reads_a_file"])}`],
    "an entry that states part 2 gets the row of part 2 only",
  );
  assert.deepEqual(readerEntryParts(split, meta, entryWith([2])[0]), { parts: [2] });
  assert.deepEqual(readerEntryParts(split, meta, entryWith(null)[0]), readerLibraryParts(split, meta, [parent]));
  assert.throws(
    () => rowsFor(statedSelection, entryWith([split.parts + 1])),
    new RegExp(`states part ${split.parts + 1} of meerkat-meta, whose library tests compile in ${split.parts} parts`),
    "a stated part the split does not have is an inventory error",
  );
}

// A reader row that keeps a split library's whole test binary is named where
// a person reads a hosted run: the plan's GitHub output carries
// reader_whole_library, the changes job passes it on, and the gate prints it
// as a warning.
if (section()) {
  const github = run(["--format", "github", "--event", "push", "--", "meta/console/vite.config.ts"]);
  assert.equal(github.status, 0, github.stderr);
  const lines = Object.fromEntries(github.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  assert.ok(Object.hasOwn(lines, "reader_whole_library"), "the plan's GitHub output has reader_whole_library");
  assert.equal(lines.reader_whole_library, "", "and it is empty when every reader row builds a part");
  const ciWorkflow = readFileSync(resolve(root, ".github/workflows/ci.yml"), "utf8");
  assert.ok(
    jobLines(ciWorkflow, "changes").includes("      reader_whole_library: ${{ steps.plan.outputs.reader_whole_library }}"),
    "the changes job passes reader_whole_library on",
  );
  const gate = jobLines(ciWorkflow, "gate");
  assert.ok(gate.includes("          READER_WHOLE_LIBRARY: ${{ needs.changes.outputs.reader_whole_library }}"), "the gate reads it");
  const at = gate.indexOf('          if [[ -n "${READER_WHOLE_LIBRARY}" ]]; then');
  assert.ok(at >= 0, "the gate looks at it");
  assert.equal(
    gate[at + 1],
    '            echo "::warning title=Reader row builds a whole library test binary::a reader row keeps the whole library test binary of a package whose library tests compile in parts: ${READER_WHOLE_LIBRARY}"',
    "and prints the rows as a warning",
  );
}

// Bazel graph check selection: Bazel-relevant paths, any Cargo manifest, and
// moved or deleted Rust files select it; documentation does not.
if (section()) {
  const plan = planFor(["crates/meerkat-core/BUILD.bazel"]);
  assert.equal(plan.bazel_graph, true, "a BUILD-only diff selects the Bazel graph check");
  assert.equal(plan.examples_browser, false);
}
if (section()) {
  for (const path of ["MODULE.bazel", "MODULE.bazel.lock", ".bazelrc", ".bazelversion", "tools/bazel/defs.bzl", "tools/buildbuddy/README.md", "scripts/generate-bazel-rust-builds.mjs", "scripts/rust-source-text.mjs", "scripts/rust-test-selector.mjs", "scripts/non-shipping-features.json", "Cargo.lock"]) {
    assert.equal(planFor([path]).bazel_graph, true, `${path} selects the Bazel graph check`);
  }
}
if (section()) {
  const plan = planFor(["docs/index.mdx", "README.md"]);
  assert.equal(plan.bazel_graph, false, "a docs-only diff does not select the Bazel graph check");
  assert.equal(plan.examples_browser, false, "a docs-only diff does not select the example suites");
  assert.equal(plan.example_web, false, "a docs-only diff does not select the example web suites");
}
if (section()) {
  const plan = planFor(["crates/meerkat-core/Cargo.toml"]);
  assert.equal(plan.bazel_graph, true, "a Cargo.toml change selects the Bazel graph check");
}
if (section()) {
  const plan = planFor(["crates/meerkat-core/src/lib.rs"]);
  assert.equal(plan.bazel_graph, false, "an in-place Rust edit leaves the graph unchanged");
}
if (section()) {
  // A rename inside crates/: the old path no longer exists, the new one does.
  const plan = planFor(["crates/meerkat-core/src/renamed_away_for_selftest.rs", "crates/meerkat-core/src/lib.rs"]);
  assert.equal(plan.bazel_graph, true, "a crates/ rename selects the Bazel graph check");
  assert.deepEqual(plan.removed_paths, ["crates/meerkat-core/src/renamed_away_for_selftest.rs"]);
}
if (section()) {
  const result = run(["--format", "github", "--", "crates/meerkat-core/BUILD.bazel"]);
  const lines = Object.fromEntries(result.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  assert.equal(lines.bazel_graph, "true");
  assert.equal(lines.examples_browser, "false");
}

// Example suites selection: the TypeScript and Python SDKs and example
// sources select them; example documentation does not.
if (section()) {
  for (const path of ["sdks/typescript/src/index.ts", "sdks/python/meerkat/__init__.py", "examples/037-live-webrtc-web/app.js", "examples/tests/sdk-examples.test.mjs", "examples/package-lock.json"]) {
    assert.equal(planFor([path]).examples_browser, true, `${path} selects the example suites`);
  }
  assert.equal(planFor(["examples/037-live-webrtc-web/README.md"]).examples_browser, false);
  assert.equal(planFor(["crates/meerkat-core/src/lib.rs"]).examples_browser, false);
}

// Example web suites selection: the sdks/web runtime, the crates it builds
// from, and the sources of examples 031, 032 and 033 select them; their
// documentation, other examples and unrelated crates do not.
if (section()) {
  // Dependency-only Rust changes must run both the browser examples and
  // WASM timer tests, whose workflow jobs share the example_web flag.
  for (const path of [
    "crates/meerkat-core/src/time_compat/wasm.rs",
    "crates/meerkat-core/src/lib.rs",
    "crates/meerkat-runtime/src/lib.rs",
    "crates/meerkat-session/src/lib.rs",
    "crates/meerkat-mob/src/lib.rs",
    "crates/meerkat-machine-kernels/src/lib.rs",
  ]) {
    const plan = planFor([path]);
    assert.equal(plan.mode, "packages", `${path} selects its owning package`);
    assert.equal(plan.packages.length, 1, `${path} does not escalate to the workspace`);
    assert.ok(plan.closure.includes("meerkat-web-runtime"), `${path} reaches the web runtime through dependencies`);
    assert.equal(plan.wasm, true, `${path} selects the WASM build`);
    assert.equal(plan.example_web, true, `${path} selects the browser and WASM timer suites`);
  }
  for (const path of [
    "sdks/web/scripts/build-wasm.mjs",
    "sdks/web/src/index.ts",
    "crates/meerkat-web-runtime/src/lib.rs",
    "crates/meerkat-contracts/src/lib.rs",
    "examples/031-wasm-mini-diplomacy-sh/web/tests/regression.test.mjs",
    "examples/032-wasm-webcm-agent/web/package.json",
    "examples/033-the-office-demo-sh/web/tests/regression.cjs",
  ]) {
    assert.equal(planFor([path]).example_web, true, `${path} selects the example web suites`);
  }
  for (const path of [
    "examples/033-the-office-demo-sh/README.md",
    "examples/037-live-webrtc-web/app.js",
    "sdks/typescript/src/index.ts",
    "crates/meerkat-core/README.md",
    "CHANGELOG.md",
  ]) {
    assert.equal(planFor([path]).example_web, false, `${path} does not select the example web suites`);
  }
  for (const path of ["crates/meerkat-rpc/src/lib.rs", "crates/meerkat-cli/src/main.rs"]) {
    const plan = planFor([path]);
    assert.equal(plan.mode, "packages", `${path} still selects its Rust package`);
    assert.ok(!plan.closure.includes("meerkat-web-runtime"), `${path} has no reverse dependency on the web runtime`);
    assert.equal(plan.example_web, false, `${path} does not select the browser and WASM timer suites`);
  }
  for (const path of ["Cargo.lock", ".cargo/config.toml"]) {
    const plan = planFor([path]);
    assert.equal(plan.mode, "workspace", `${path} selects the workspace`);
    assert.equal(plan.example_web, true, `${path} selects the browser and WASM timer suites`);
  }
  for (const path of ["sdks/web/src/index.ts", "crates/meerkat-core/src/time_compat/wasm.rs"]) {
    const result = run(["--format", "github", "--", path]);
    assert.equal(result.status, 0, result.stderr);
    const lines = Object.fromEntries(result.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
    assert.equal(lines.example_web, "true", `${path} selects the suites in GitHub output`);
  }
}

// Feature-combination checks (#1687): each clippy shard gives a Bazel-set job
// (its packages under their Bazel test feature set) and a matrix job (their
// other Bazel library/binary sets and their Make feature-matrix rows), and a
// Clippy chain head's widest Bazel library/binary set is a job of its own.
if (section()) {
  const rows = (plan) => plan.feature_check_jobs.flatMap((job) => job.commands);
  // #1595: meerkat-mob-mcp's lib tests under Bazel's `openai-live` alone.
  const mobMcp = planFor(["crates/meerkat-mob-mcp/src/lib.rs"]);
  assert.deepEqual(
    mobMcp.feature_check_jobs.map((job) => job.name),
    mobMcp.shards.flatMap((shard) => [`${shard.name} bazel set`, `${shard.name} matrix`]).filter((name) =>
      mobMcp.feature_check_jobs.some((job) => job.name === name),
    ),
  );
  assert.equal(mobMcp.feature_check_jobs[0].name, `${mobMcp.shards[0].name} bazel set`);
  assert.equal(mobMcp.feature_check_jobs[0].commands.length, 1, "the Bazel-set job holds only the Bazel row");
  assert.equal(
    rows(mobMcp)[0],
    "-p meerkat-mob-mcp --no-default-features --features meerkat-mob-mcp/openai-live --lib --bins --tests",
  );
  // #1558: `meerkat-mob --no-default-features` from the Make feature matrix,
  // and the production library variant without `test-support`.
  const mob = planFor(["crates/meerkat-mob/src/lib.rs"]);
  assert.match(rows(mob)[0], /^-p meerkat-mob --no-default-features --features \S*meerkat-mob\/test-support\S* --lib --tests$/);
  assert.ok(rows(mob).includes("-p meerkat-mob --no-default-features"), "the Make matrix row for meerkat-mob runs");
  assert.ok(rows(mob).includes("-p meerkat-mob --no-default-features --features runtime-adapter"));
  assert.ok(
    rows(mob).some((row) => /^-p meerkat-mob --no-default-features --features \S+ --lib$/.test(row) && !row.includes("test-support")),
    "the production library set without test-support is checked",
  );
  // A production target selects its release feature set (no test-only
  // feature) under //tools/bazel:release_build; both branches are checked.
  const core = planFor(["crates/meerkat-core/src/lib.rs"]);
  const coreRows = rows(core).filter((row) => row.startsWith("-p meerkat-core ") && row.endsWith(" --lib"));
  assert.ok(
    coreRows.some((row) => !row.includes("test-support")),
    "the release-configuration feature set of meerkat-core is checked",
  );
  assert.ok(
    coreRows.some((row) => row.includes("test-support")),
    "the default-configuration feature set of meerkat-core is checked",
  );
  // A bin-only package gets no --lib; weak dependency features stay out.
  const cli = planFor(["crates/meerkat-cli/src/main.rs"]);
  assert.match(rows(cli)[0], /^-p rkat --no-default-features --features \S+ --bins --tests$/);
  assert.ok(!rows(cli)[0].includes("?"), "weak dependency features are not passed to Cargo");
  for (const row of rows(cli)) {
    assert.match(row, /^-p rkat /, `${row} belongs to the changed package`);
  }
  // A workspace plan checks every package, shard by shard (the weight-packed
  // shards, not the Clippy head split), and runs every Make feature-matrix
  // check row with the shard that holds its package.
  const workspace = planFor(["Cargo.toml"]);
  // Core's packages only: the checks replay Core's Bazel feature sets, and
  // no Bazel target builds a product's crates.
  assert.deepEqual(
    workspace.feature_check_shards.flatMap((shard) => shard.packages).sort(),
    workspace.packages.filter((name) => workspace.package_model[name].product === CORE),
    "feature-check shards partition Core's packages",
  );
  assert.ok(workspace.feature_check_jobs.length <= 2 * workspace.feature_check_shards.length + MOB_CHAIN_CLIPPY_HEADS.length);
  for (const job of workspace.feature_check_jobs) {
    const shard = job.name.endsWith(" widest set")
      ? workspace.feature_check_shards.find((candidate) => candidate.packages.includes(job.packages[0]))
      : workspace.feature_check_shards.find(
          (candidate) => job.name === `${candidate.name} bazel set` || job.name === `${candidate.name} matrix`,
        );
    assert.ok(shard, `feature-check job ${job.name} follows a clippy shard`);
    for (const row of job.commands) {
      for (const [, name] of row.matchAll(/-p (\S+)/g)) {
        assert.ok(shard.packages.includes(name), `${job.name}: ${name} belongs to the shard`);
      }
    }
  }
  const bazelChecked = new Set(
    workspace.feature_check_jobs
      .filter((job) => job.name.endsWith(" bazel set"))
      .flatMap((job) => [...job.commands[0].matchAll(/-p (\S+)/g)].map((match) => match[1])),
  );
  for (const name of ["meerkat", "meerkat-mob", "meerkat-mob-mcp", "rkat", "meerkat-core"]) {
    assert.ok(bazelChecked.has(name), `the workspace plan checks ${name} under its Bazel test set`);
  }
  // A chain head's widest Bazel library/binary set (rkat's and meerkat-rpc's
  // production sets) is one command in a job of its own, and no other job
  // runs it.
  const widest = workspace.feature_check_jobs.filter((job) => job.name.endsWith(" widest set"));
  for (const name of ["rkat widest set", "rpc widest set"]) {
    assert.ok(widest.some((job) => job.name === name), `the workspace plan checks the ${name} in a job of its own`);
  }
  for (const job of widest) {
    assert.ok(MOB_CHAIN_CLIPPY_HEADS.includes(job.packages[0]), `${job.name} belongs to a chain head`);
    assert.equal(job.commands.length, 1, `${job.name} is one command`);
    assert.match(job.commands[0], new RegExp(`^-p ${job.packages[0]} --no-default-features --features \\S+`), `${job.name} checks a feature set`);
    const elsewhere = workspace.feature_check_jobs.filter((other) => other !== job).flatMap((other) => other.commands);
    assert.ok(!elsewhere.includes(job.commands[0]), `${job.name} runs once`);
  }
  for (const row of [
    "-p meerkat-client --no-default-features",
    "-p meerkat-tools --no-default-features --features comms,mcp",
    "-p meerkat --no-default-features --features session-store,meerkat-store/jsonl",
  ]) {
    assert.ok(rows(workspace).includes(row), `workspace plan runs the Make row ${row}`);
  }
  // A plan without a Rust change has no feature checks; GitHub output keeps
  // a well-formed placeholder matrix behind a zero count.
  const docs = planFor(["docs/guides/deploying.mdx"]);
  assert.deepEqual(docs.feature_check_jobs, []);
  const github = run(["--format", "github", "--", "docs/guides/deploying.mdx"]);
  assert.equal(github.status, 0, github.stderr);
  const lines = Object.fromEntries(github.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  assert.equal(lines.feature_check_count, "0");
  assert.deepEqual(JSON.parse(lines.feature_check_matrix).include, [{ name: "none", commands: "" }]);
  // Nor a closure check: its matrix keeps a placeholder behind a zero count.
  assert.equal(lines.closure_check, "false");
  assert.equal(lines.closure_check_count, "0");
  assert.deepEqual(JSON.parse(lines.closure_check_matrix).include, [{ name: "none", product: "none", packages: "" }]);
}

// A change to the lane definitions runs the lanes they define.
if (section()) {
  for (const path of [
    ".github/workflows/ci.yml",
    "scripts/ci-cargo-lanes.mjs",
    "scripts/ci-cargo-lanes-selftest.mjs",
    "scripts/ci-hook-coverage.mjs",
    "scripts/ci-connect-composition.sh",
    "scripts/ci-verify-row-binaries.mjs",
    "scripts/ci-non-rust-readers.mjs",
  ]) {
    const plan = planFor([path]);
    assert.equal(plan.bazel_graph, true, `${path} selects the Bazel graph check`);
    assert.equal(plan.examples_browser, true, `${path} selects the example suites`);
    assert.equal(plan.example_web, true, `${path} selects the example web suites`);
  }
}

// Hook parity: workspace-unified features. meerkat-mcp's form_elicitation
// and lifecycle_contract require test-support, which only the feature
// unification of Core's whole workspace enables (a package-scoped build has
// none), so their row must carry it. Without a lib-row runner the lib tests of the scope run
// in the push-to-main unit lanes (and nightly under the workspace feature
// set); with one, in the push's lib row.
if (section()) {
  const plan = planFor(["crates/meerkat-mcp/src/lib.rs"]);
  assertLanes(plan, "mcp touch");
  const row = plan.closure_test_rows.find((candidate) => candidate.binaries.includes("meerkat-mcp::form_elicitation"));
  assert.ok(row, "a row runs meerkat-mcp's form_elicitation");
  assert.ok(row.binaries.includes("meerkat-mcp::lifecycle_contract"), "and lifecycle_contract");
  assert.equal(row.package_flags, selectionFlags(CORE), "under Core's whole-workspace resolution, which enables test-support");
  assert.equal(
    checkHookCoverage(plan).map["meerkat-mob::lib::meerkat_mob"],
    "unit lanes (main, nightly): workspace unit lane",
    "without a lib-row runner, the unit lanes run meerkat-mob's lib tests",
  );
  assert.ok(
    plan.main_unit_shards.some((shard) => shard.packages.includes("meerkat-mcp")) &&
      plan.main_archive_builds.some((build) => build.package_flags === testRowFlags("-p meerkat-mob")),
    "the push-to-main unit lanes hold the scope's lib tests",
  );
  const withRunner = planFor(["crates/meerkat-mcp/src/lib.rs"], ["--lib-row-runner", "ubuntu-24.04"]);
  assertLanes(withRunner, "mcp touch, lib-row runner");
  assert.ok(
    withRunner.closure_test_rows.some((candidate) => candidate.lane === "lib" && candidate.packages.includes("meerkat-mob")),
    "with one, meerkat-mob's lib tests run in the push's lib row",
  );
}

// The hook's named lanes keep the hook's own flags.
if (section()) {
  const plan = planFor(["crates/meerkat-mob/src/lib.rs"]);
  assertLanes(plan, "mob touch");
  const pick = (lane) => {
    const row = plan.closure_test_rows.find((candidate) => candidate.lane === lane);
    assert.ok(row, `the mob plan has a ${lane} row`);
    return { packages: row.package_flags, tests: row.test_flags, profile: row.profile, filter: row.filter, no_tests: row.no_tests };
  };
  assert.deepEqual(pick("headcanonical"), {
    packages: "-p meerkat-mob --features meerkat-mob/test-support",
    tests: "--test cold_restart_mob_resume",
    profile: "ci-integration",
    filter: "binary(cold_restart_mob_resume)",
    no_tests: "fail",
  });
  assert.deepEqual(pick("e2e-fast"), {
    packages: selectionFlags(CORE),
    tests: "--test e2e_fast_lane",
    profile: "ci-unit",
    filter: "binary(e2e_fast_lane)",
    no_tests: "fail",
  });
}

// Readers of non-Rust inputs: a docs-only change has no Cargo lanes but runs
// the tests that read docs/ (and the whole-checkout audits), with the
// workspace feature set, as the hook did on every push.
if (section()) {
  const plan = planFor(["docs/index.mdx"]);
  assert.equal(plan.rust_changed, false);
  assert.deepEqual(plan.closure, []);
  for (const name of ["rkat", "meerkat-machine-schema", "xtask"]) {
    assert.ok(plan.reader_packages.includes(name), `docs/index.mdx selects its reader ${name}`);
  }
  assertHookParity(plan, "docs reader");
  assert.ok(plan.closure_test_rows.length > 0, "a docs change runs its readers' rows");
  const github = run(["--format", "github", "--", "docs/index.mdx"]);
  assert.equal(github.status, 0, github.stderr);
  const lines = Object.fromEntries(github.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  assert.equal(lines.closure_test_count, String(plan.closure_test_rows.length));
  // The rows of both waves (long rows first).
  const rowsOf = (key) => JSON.parse(lines[key]).include.filter((row) => row.name !== "none");
  assert.equal(rowsOf("closure_test_matrix").length + rowsOf("closure_test_rest_matrix").length, plan.closure_test_rows.length);
  assert.equal(Number(lines.closure_test_first_count) + Number(lines.closure_test_rest_count), plan.closure_test_rows.length);
  assert.equal(lines.hook_retained_lanes, "workspace unit lane", "the plan log names the lane it leaves without a row");
  assert.equal(lines.hook_retained_count, String(plan.hook_coverage.hook_retained));
}

// Reader rows: the exact targets that read a changed non-Rust input, where
// no other lane of the plan runs them.
if (section()) {
  const outputs = (args) => {
    const result = run(["--format", "github", ...args]);
    assert.equal(result.status, 0, result.stderr);
    return Object.fromEntries(result.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  };
  const rowsOf = (plan) => plan.reader_rows.map((row) => `${row.name} | ${row.package_flags} | ${row.test_flags}`);
  // A docs edit on a pull request: the machine-authority docs alignment
  // test and xtask's static lanes, filtered to the tests that read docs/,
  // and xtask's lib and bins (its library reads docs/: the
  // authority-language gate, whose live-docs test is a library test). The
  // package's test targets, like every test target a pull request's unit
  // lanes leave, are the push's closure-tests rows' and named; so is rkat's
  // doc-example test, which compiles meerkat-mob.
  const staticLanes =
    "reader xtask:test:buildbuddy_static_lanes | -p xtask | --test buildbuddy_static_lanes -E test(/(^|::)(deprecated_backend_references_stay_rejected_only|generated_header_truthfulness_is_clean|retired_public_surface_tokens_stay_out_of_unowned_paths|retired_session_control_names_are_absent)$/)";
  const pullRequest = planFor(["docs/index.mdx"], ["--event", "pull_request"]);
  assert.deepEqual(rowsOf(pullRequest), [
    `reader machine-schema:test:docs_machine_authority_alignment | ${testRowFlags("-p meerkat-machine-schema")} | --test docs_machine_authority_alignment -E test(/(^|::)(doctrine_count_claims_match_canonical_registry)$/)`,
    "reader xtask:package | -p xtask | --lib --bins",
    staticLanes,
  ]);
  assert.deepEqual(pullRequest.reader_rows.map((row) => row.reads), [["docs/index.mdx"], ["docs/index.mdx"], ["docs/index.mdx"]]);
  assert.deepEqual(pullRequest.deferred_to_push.reader_rows, ["rkat:test:doc_examples_fixture", "xtask:package test targets"]);
  const prLines = outputs(["--event", "pull_request", "--", "docs/index.mdx"]);
  assert.equal(prLines.integration_count, "3", "the integration lane runs the reader rows");
  assert.deepEqual(JSON.parse(prLines.integration_matrix).include.map((row) => [row.name, row.packages, row.tests]), [
    [
      "reader machine-schema:test:docs_machine_authority_alignment",
      testRowFlags("-p meerkat-machine-schema"),
      "--test docs_machine_authority_alignment -E test(/(^|::)(doctrine_count_claims_match_canonical_registry)$/)",
    ],
    ["reader xtask:package", "-p xtask", "--lib --bins"],
    staticLanes.split(" | "),
  ]);
  assert.match(prLines.deferred_to_push, /(^|; )reader rows rkat:test:doc_examples_fixture, xtask:package test targets($|;)/, "the gate prints the readers left to the push");
  // Every push plans xtask's machine-authority contracts, a whole-checkout
  // audit whose test target needs a feature the closure-tests rows do not
  // build, unless an xtask integration suite with that feature runs.
  const machineContracts = "reader xtask:test:machines_contracts | -p xtask --features machine-authority | --test machines_contracts -E test(/(^|::)(canonical_machine_inventory_matches_docs_and_artifact_bundle|live_flow_runtime_reducer_transitions_are_mob_machine_command_gated|live_mob_runtime_catalog_commands_fail_close_on_matching_machine_inputs)$/)";
  // The docs-only push: its closure-tests rows run the readers' test
  // targets they build, rkat's doc-example test among them; with no main
  // unit lane, reader rows run the lib and bin targets.
  const docsPush = planFor(["docs/index.mdx"]);
  assert.deepEqual(rowsOf(docsPush), ["reader xtask:package | -p xtask | --lib --bins", machineContracts]);
  assert.ok(
    docsPush.closure_test_rows.some((row) => row.binaries.includes("rkat::doc_examples_fixture")),
    "the docs-only push runs rkat's doc-example test in its closure-tests rows",
  );
  // A Rust-relevant push runs every package's lib and bins in main unit.
  assert.deepEqual(rowsOf(planFor(["docs/index.mdx", "crates/meerkat-core/src/lib.rs"])), [machineContracts]);
  assert.deepEqual(planFor(["crates/xtask/src/lib.rs"]).reader_rows, [], "xtask's own suite runs its contracts");
  // A pull request that runs xtask's unit lane and integration suite plans
  // no xtask row; one whose suite runs xtask's test targets keeps the lib
  // and bins.
  assert.ok(
    !planFor(["docs/index.mdx", "crates/xtask/src/lib.rs"], ["--event", "pull_request"]).reader_rows.some((row) => row.packages[0] === "xtask"),
    "xtask's own lanes run its readers",
  );
  const sdk = planFor(["sdks/python/meerkat/generated/types.py"], ["--event", "pull_request"]);
  assert.deepEqual(rowsOf(sdk), ["reader xtask:package | -p xtask | --lib --bins"]);
  assert.deepEqual(sdk.deferred_to_push.reader_rows, ["integration-tests:package"]);
  // A CHANGELOG edit runs xtask's static lanes, filtered to their readers.
  assert.deepEqual(rowsOf(planFor(["CHANGELOG.md"], ["--event", "pull_request"])), [
    "reader xtask:test:buildbuddy_static_lanes | -p xtask | --test buildbuddy_static_lanes -E test(/(^|::)(deprecated_backend_references_stay_rejected_only|generated_header_truthfulness_is_clean|retired_public_surface_tokens_stay_out_of_unowned_paths)$/)",
  ]);
  // A path only the whole-checkout readers select (live audits): a pull
  // request leaves them to the push, whose closure-tests rows run the test
  // targets they build, and a reader row the one they do not.
  const license = planFor(["LICENSE-MIT"], ["--event", "pull_request"]);
  assert.deepEqual([license.reader_rows, license.deferred_to_push.reader_rows], [[], []]);
  assert.deepEqual(rowsOf(planFor(["LICENSE-MIT"])), [machineContracts]);
  // That row runs in the integration lane, which waits for the stagger job
  // (the rest wave), and in no first-wave matrix: it never takes a runner
  // before the push's long rows.
  const licenseLines = outputs(["--", "LICENSE-MIT"]);
  assert.deepEqual(JSON.parse(licenseLines.integration_matrix).include.map((row) => row.name), ["reader xtask:test:machines_contracts"]);
  for (const key of ["shard_matrix", "main_unit_shard_matrix", "closure_test_matrix", "feature_check_matrix"]) {
    assert.doesNotMatch(licenseLines[key], /machines_contracts/, `${key} holds no reader row`);
  }
  assert.ok(
    jobLines(readFileSync(resolve(root, ".github/workflows/ci.yml"), "utf8"), "integration").includes("    needs: [changes, stagger]"),
    "the integration lane waits for the stagger job",
  );
  // A test target whose required features the closure-tests rows do not
  // build runs with them on the push; one that needs live-provider
  // credentials runs in no CI lane and is named, not deferred.
  const browser = "tests/live_smoke/browser/harness/gpt-live-peer-e2e.mjs";
  const browserPush = planFor([browser]);
  assert.deepEqual(rowsOf(browserPush), [
    "reader integration-tests:package | -p meerkat-integration-tests | --lib --bins",
    "reader integration-tests:test:gpt_live_replay | -p meerkat-integration-tests --features gpt-live-replay | --test gpt_live_replay",
    machineContracts,
  ]);
  assert.deepEqual(browserPush.reader_not_run, ["integration-tests:test:gpt_live_public_e2e"]);
  const browserPr = planFor([browser], ["--event", "pull_request"]);
  assert.deepEqual(
    [browserPr.reader_rows, browserPr.deferred_to_push.reader_rows, browserPr.reader_not_run],
    [[], ["integration-tests:package", "integration-tests:test:gpt_live_replay"], ["integration-tests:test:gpt_live_public_e2e"]],
  );
  const browserLines = outputs(["--event", "pull_request", "--", browser]);
  assert.equal(browserLines.reader_not_run, "integration-tests:test:gpt_live_public_e2e", "the gate names the readers no lane runs");
  assert.doesNotMatch(browserLines.deferred_to_push, /gpt_live_public_e2e/, "and does not call them deferred");
  // An in-crate doc the crate compiles in selects the crate like its code
  // (no reader row: the crate's own lanes run); other in-crate docs select
  // nothing.
  for (const event of ["pull_request", "push"]) {
    // Only the push's whole-checkout reader row (above) remains.
    const wholeCheckout = event === "push" ? [machineContracts] : [];
    const skill = planFor(["crates/meerkat-hooks/skills/hook-authoring/SKILL.md"], ["--event", event]);
    assert.deepEqual([skill.mode, skill.packages, rowsOf(skill)], ["packages", ["meerkat-hooks"], wholeCheckout], `${event}: a compiled-in skill`);
    for (const doc of ["crates/meerkat-core/README.md", "crates/meerkat-mob-mcp/LIVE_DELEGATION.md"]) {
      const plan = planFor([doc], ["--event", event]);
      assert.deepEqual([plan.mode, rowsOf(plan)], ["none", wholeCheckout], `${event}: ${doc}`);
    }
  }
}

// Core's whole-workspace lanes select Core's members only, each product's
// lanes that product's packages: a bare `--workspace` row would compile
// Core's crates with the products' feature requests, and a product's test
// binary counts only in a row with its own product's selection.
if (section()) {
  const plan = planFor(["crates/meerkat-mob-mcp/src/lib.rs"], ["--event", "push"]);
  const baseline = checkHookCoverage(plan);
  assert.deepEqual([baseline.missing, baseline.errors], [[], []], "the planned rows cover the hook and the products");
  assert.ok(baseline.product_binaries > 0, "the push's scope reaches the products' test binaries");
  for (const product of PRODUCTS.filter((entry) => entry.name !== CORE)) {
    const rows = plan.closure_test_rows.filter((row) => row.product === product.name);
    assert.ok(rows.length > 0, `${product.name}'s test binaries run in rows of their own`);
    for (const row of rows) {
      assert.equal(row.package_flags, selectionFlags(product.name), `${row.name} selects exactly ${product.name}'s packages`);
    }
  }
  const mutate = (change) => {
    const copy = JSON.parse(JSON.stringify(plan));
    change(copy);
    return checkHookCoverage(copy);
  };
  const coreRow = (copy) => copy.closure_test_rows.find((row) => row.product === CORE && row.lane === "tests");
  const bare = mutate((copy) => {
    coreRow(copy).package_flags = "--workspace";
  });
  assert.ok(
    bare.errors.some((error) => error.includes("must exclude exactly the other products' packages")),
    "a bare --workspace row is refused",
  );
  const partial = mutate((copy) => {
    coreRow(copy).package_flags = selectionFlags(CORE).split(" --exclude ").slice(0, -1).join(" --exclude ");
  });
  assert.ok(
    partial.errors.some((error) => error.includes("must exclude exactly the other products' packages")),
    "a Core row that leaves one product package in is refused",
  );
  // No dev-dependency turns a member's test features on: a Core row without
  // them would compile its tests without them.
  const featureless = mutate((copy) => {
    coreRow(copy).package_flags = SELECTIONS.selections.get(CORE).flags;
  });
  assert.ok(
    featureless.errors.some((error) => error.includes("must pass exactly Core's test features")),
    "a Core row without the members' test features is refused",
  );
  const metaRow = (copy) => copy.closure_test_rows.find((row) => row.product === "meta");
  const metaKey = (() => {
    const [binary] = metaRow(plan).binaries;
    const [name, test] = binary.split("::");
    return `${name}::test::${test}`;
  })();
  const borrowed = mutate((copy) => {
    metaRow(copy).package_flags = selectionFlags(CORE);
  });
  assert.ok(
    borrowed.missing.includes(metaKey) || borrowed.errors.some((error) => error.includes(metaRow(plan).name)),
    "a product's binary does not count in a row with Core's selection",
  );
}

// The coverage checker on mutated plans: each mutation is a way a row change
// could narrow what CI runs, and each must be reported. The plan has the lib
// row (a runner named for it), so the lib mutations have a row to change.
if (section()) {
  const plan = planFor(["crates/meerkat-mcp/src/lib.rs"], ["--lib-row-runner", "ubuntu-24.04"]);
  const baseline = checkHookCoverage(plan);
  assert.deepEqual([baseline.missing, baseline.errors], [[], []], "the planned rows cover the hook");
  const mutate = (change) => {
    const copy = JSON.parse(JSON.stringify(plan));
    change(copy);
    return checkHookCoverage(copy);
  };
  const mcpRow = (copy) => copy.closure_test_rows.find((row) => row.binaries.includes("meerkat-mcp::form_elicitation"));
  // A dropped row leaves its binaries uncovered.
  const dropped = mutate((copy) => {
    copy.closure_test_rows = copy.closure_test_rows.filter((row) => row !== mcpRow(copy));
  });
  assert.ok(dropped.missing.includes("meerkat-mcp::test::form_elicitation"), "a dropped row is a gap");
  // A package-scoped row is not the hook's build: Cargo refuses the
  // required-features targets, and nothing in the row counts.
  const scoped = mutate((copy) => {
    mcpRow(copy).package_flags = "-p meerkat-mcp";
  });
  assert.ok(scoped.errors.some((error) => error.includes("form_elicitation requires test-support")), "Cargo would refuse the row");
  assert.ok(scoped.missing.includes("meerkat-mcp::test::account_selection"), "the scoped set does not cover the hook");
  // A package-scoped lib row is a gap even with the workspace's own
  // features: its dependencies are not the hook's.
  const libScoped = mutate((copy) => {
    const row = copy.closure_test_rows.find((candidate) => candidate.lane === "lib");
    row.package_flags = "-p meerkat-mob --features meerkat-mob/runtime-adapter,meerkat-mob/schema,meerkat-mob/test-support";
    delete row.filter;
  });
  assert.ok(libScoped.missing.includes("meerkat-mob::lib::meerkat_mob"), "meerkat-mob's lib under its scoped set is a gap");
  // HeadCanonical under the workspace set is not the hook's HeadCanonical.
  const headCanonical = mutate((copy) => {
    const row = copy.closure_test_rows.find((candidate) => candidate.lane === "headcanonical");
    row.package_flags = "-p meerkat-mob --features meerkat-mob/test-support,meerkat-mob/schema";
  });
  assert.ok(headCanonical.missing.includes("HeadCanonical::meerkat-mob::cold_restart_mob_resume"), "HeadCanonical keeps the hook's flags");
  // A profile whose default-filter drops a binary does not run it.
  const filtered = mutate((copy) => {
    copy.closure_test_rows.find((candidate) => candidate.lane === "e2e-fast").profile = "ci-integration";
  });
  assert.ok(filtered.missing.includes("meerkat-integration-tests::test::e2e_fast_lane"), "ci-integration drops e2e_fast_lane");
  // A row's binary list is what its job checks nextest against: it must be
  // exactly what the row runs.
  const overlisted = mutate((copy) => {
    copy.closure_test_rows.find((row) => row.lane === "lib").binaries.push("meerkat-machine-derive");
  });
  assert.ok(overlisted.errors.some((error) => error.includes("lists binaries it does not run (meerkat-machine-derive)")), "a row cannot list a binary it does not run");
  const underlisted = mutate((copy) => {
    const row = copy.closure_test_rows.find((candidate) => candidate.lane === "lib");
    delete row.filter;
  });
  assert.ok(underlisted.errors.some((error) => error.includes("runs binaries it does not list")), "a row cannot run binaries it does not list");
  // A narrower scope than the closure is caught by the selftest's own
  // test-scope assertion (the checker trusts plan.test_scope).
  assert.throws(() => assertHookParity({ ...plan, test_scope: plan.packages }, "narrowed scope"));
  // Every row-executing step is bound: with no workflow, each one is missing.
  const unbound = checkHookCoverage(plan, { workflowText: "" });
  assert.equal(unbound.errors.length, rowStepBindings().length, "every row-executing step is bound");
  assert.deepEqual(rowStepBindings().map((spec) => spec.job), ["closure-tests", "closure-tests-rest"], "both closure-tests waves are bound");
}

// What a plan may leave without a row: the lib binaries of a lane of the
// lane script, nothing else; and a row runs where its bound job runs.
if (section()) {
  const plan = planFor(["crates/meerkat-mcp/src/lib.rs"]);
  const baseline = checkHookCoverage(plan);
  assert.deepEqual([baseline.missing, baseline.errors], [[], []], "the rows and the kind(lib) lane cover the lane script");
  assert.ok(baseline.hook_retained > 0, "the plan leaves lib binaries to the unit lanes");
  const mutate = (change) => {
    const copy = JSON.parse(JSON.stringify(plan));
    change(copy);
    return checkHookCoverage(copy);
  };
  const unretained = mutate((copy) => {
    copy.hook_retained_lanes = [];
  });
  assert.ok(unretained.missing.includes("meerkat-mcp::lib::meerkat_mcp"), "a lib binary that neither runs is a gap");
  // A retained lane exempts lib binaries only: leaving the integration lane
  // without rows exempts none of its tests, and the lib binaries lose their
  // lane.
  const integrationKept = mutate((copy) => {
    copy.hook_retained_lanes = ["workspace integration lane"];
    copy.closure_test_rows = copy.closure_test_rows.filter((row) => !row.binaries.includes("meerkat-mcp::form_elicitation"));
  });
  assert.ok(integrationKept.missing.includes("meerkat-mcp::test::form_elicitation"), "the integration lane's tests still need rows");
  assert.ok(integrationKept.missing.includes("meerkat-mcp::lib::meerkat_mcp"), "and the lib binaries their own lane");
  const unknownLane = mutate((copy) => {
    copy.hook_retained_lanes = ["workspace lib lane"];
  });
  assert.ok(
    unknownLane.errors.some((error) => error.includes("leaves \"workspace lib lane\" without a row, but the lane script has no such workspace lane")),
    "a lane the lane script does not have is refused",
  );
  assert.ok(unknownLane.missing.includes("meerkat-mcp::lib::meerkat_mcp"), "and exempts nothing");
  const elsewhere = mutate((copy) => {
    copy.closure_test_rows[0].runner = "r1-c3d-30";
  });
  assert.ok(
    elsewhere.errors.some((error) => error.includes("names runner r1-c3d-30, but job closure-tests runs on ubuntu-24.04")),
    "a row cannot name a runner its job does not run on",
  );
  // The planner fails the same way for a lib-row runner no bound job runs on,
  // and refuses an empty label.
  const r1 = run(["--format", "json", "--lib-row-runner", "r1-c3d-30", "--", "crates/meerkat-mcp/src/lib.rs"]);
  assert.equal(r1.status, 1, "a lib row on an unbound runner fails the plan");
  assert.match(r1.stderr, /row lib names runner r1-c3d-30, but job closure-tests runs on ubuntu-24\.04/);
  const empty = run(["--format", "json", "--lib-row-runner", "", "--", "crates/meerkat-mcp/src/lib.rs"]);
  assert.equal(empty.status, 1, "an empty lib-row runner is an error");
  assert.match(empty.stderr, /--lib-row-runner requires a runner label/);
}

// The bound steps: what a closure-tests row lists is what it runs, and no
// other nextest command, selection or missing binary check can hide in the
// steps the coverage model reads. Each mutation edits the real ci.yml text.
if (section()) {
  const workflow = readFileSync(resolve(root, ".github/workflows/ci.yml"), "utf8");
  assert.deepEqual(bindRowSteps(workflow), [], "the real workflow binds");
  // closure-tests and its rest-wave copy (long rows first) are bound the
  // same way: an anchor in their shared text occurs once in each, the
  // first in closure-tests, and the same mutation of the copy is refused too.
  const jobs = rowStepBindings().map((spec) => spec.job);
  const mutated = (from, to) => {
    const parts = workflow.split(from);
    assert.ok(parts.length === 2 || parts.length === jobs.length + 1, `mutation anchor is unique or once per bound job: ${from}`);
    const mutate = (index) => bindRowSteps(parts.slice(0, index + 1).join(from) + to + parts.slice(index + 1).join(from));
    if (parts.length === jobs.length + 1) {
      for (let index = 1; index < jobs.length; index += 1) {
        assert.ok(mutate(index).some((error) => error.includes(`job ${jobs[index]}:`)), `the same mutation of ${jobs[index]} is refused: ${from}`);
      }
    }
    return mutate(0);
  };
  const run = '          ./scripts/repo-cargo nextest run "${selection[@]}" --no-tests="${NO_TESTS}" --no-fail-fast --status-level slow --final-status-level slow\n';
  const runOnly = mutated(run, run.replace('"${selection[@]}"', `"\${selection[@]}" -E 'none()'`));
  assert.ok(runOnly.some((error) => error.includes("job closure-tests: the step runs")), "a run-only selection change is refused");
  const ownSelection = mutated(run, run.replace('"${selection[@]}"', '${PACKAGES} "${test_flags[@]}" --profile "${PROFILE}"'));
  assert.ok(ownSelection.some((error) => error.includes("job closure-tests: the step runs")), "a run that does not use the listed selection is refused");
  const narrowed = mutated(
    '          selection=(${PACKAGES} "${test_flags[@]}" --profile "${PROFILE}" "${filter_args[@]}" "${partition_args[@]}")\n',
    '          selection=(${PACKAGES} "${test_flags[@]}" --profile "${PROFILE}" "${filter_args[@]}" "${partition_args[@]}")\n          [[ "${NO_TESTS}" == warn ]] && filter_args=(-E "none()")\n',
  );
  assert.ok(narrowed.some((error) => error.includes("job closure-tests: the step runs")), "a later selection change is refused");
  const unchecked = mutated('          node scripts/ci-verify-row-binaries.mjs "${RUNNER_TEMP}/closure-test-list.json" "${partition_args[@]}" ${BINARIES}\n', "");
  assert.ok(unchecked.some((error) => error.includes("job closure-tests: the step runs")), "a step without the binary check is refused");
  // A partitioned row's check must know its partition, and its partition
  // cannot be changed or dropped after the input mapping.
  const unpartitionedCheck = mutated(
    '          node scripts/ci-verify-row-binaries.mjs "${RUNNER_TEMP}/closure-test-list.json" "${partition_args[@]}" ${BINARIES}\n',
    '          node scripts/ci-verify-row-binaries.mjs "${RUNNER_TEMP}/closure-test-list.json" --partition count:1/1 ${BINARIES}\n',
  );
  assert.ok(unpartitionedCheck.some((error) => error.includes("job closure-tests: the step runs")), "an altered binary check partition is refused");
  const partitionLine = '          if [[ -n "${PARTITION}" ]]; then partition_args=(--partition "${PARTITION}"); fi\n';
  const repartitioned = mutated(partitionLine, partitionLine.replace('--partition "${PARTITION}"', "--partition count:1/2"));
  assert.ok(repartitioned.some((error) => error.includes("job closure-tests: the step runs")), "an altered partition is refused");
  const unpartitioned = mutated(partitionLine, "");
  assert.ok(unpartitioned.some((error) => error.includes("job closure-tests: the step runs")), "a dropped partition is refused");
  const partitionMapping = "          MIN_STACK: ${{ matrix.rust_min_stack }}\n          PARTITION: ${{ matrix.partition }}\n";
  const partitionRemapped = mutated(partitionMapping, "          MIN_STACK: ${{ matrix.rust_min_stack }}\n          PARTITION: count:1/2\n");
  assert.ok(partitionRemapped.some((error) => error.includes("step env PARTITION")), "an altered PARTITION mapping is refused");
  // An input reassigned before it is read leaves every pinned line intact:
  // the line that reassigns it names it, and is refused.
  const selectionLine = '          selection=(${PACKAGES} "${test_flags[@]}" --profile "${PROFILE}" "${filter_args[@]}" "${partition_args[@]}")\n';
  const repackaged = mutated(selectionLine, `          PACKAGES='-p meerkat-integration-tests'\n${selectionLine}`);
  assert.ok(repackaged.some((error) => error.includes("job closure-tests: the step runs")), "a PACKAGES reassignment is refused");
  const reprofiled = mutated(selectionLine, `          export PROFILE=ci-pr\n${selectionLine}`);
  assert.ok(reprofiled.some((error) => error.includes("job closure-tests: the step runs")), "a PROFILE export is refused");
  const listLine = '          ./scripts/repo-cargo nextest list "${selection[@]}" --message-format json >"${RUNNER_TEMP}/closure-test-list.json"\n';
  const reread = mutated(listLine, `          read -r NO_TESTS <<<"warn"\n${listLine}`);
  assert.ok(reread.some((error) => error.includes("job closure-tests: the step runs")), "a NO_TESTS read is refused");
  // The test-thread stack: its MIN_STACK mapping and the line that exports it
  // are pinned, and no later line can override RUST_MIN_STACK.
  const mapping = "          NO_TESTS: ${{ matrix.no_tests }}\n          MIN_STACK: ${{ matrix.rust_min_stack }}\n";
  const remapped = mutated(mapping, "          NO_TESTS: ${{ matrix.no_tests }}\n          MIN_STACK: 1048576\n");
  assert.ok(remapped.some((error) => error.includes("step env MIN_STACK")), "an altered MIN_STACK mapping is refused");
  const stackExport = '          # The hook runs every lane on an 8 MiB test-thread stack.\n          if [[ -n "${MIN_STACK}" ]]; then export RUST_MIN_STACK="${MIN_STACK}"; fi\n';
  const reexported = mutated(stackExport, stackExport.replace('RUST_MIN_STACK="${MIN_STACK}"', "RUST_MIN_STACK=1048576"));
  assert.ok(reexported.some((error) => error.includes("job closure-tests: the step runs")), "an altered RUST_MIN_STACK export is refused");
  const unexported = mutated(stackExport, "");
  assert.ok(unexported.some((error) => error.includes("job closure-tests: the step runs")), "a removed RUST_MIN_STACK export is refused");
  const overridden = mutated(listLine, `          export RUST_MIN_STACK=1048576\n${listLine}`);
  assert.ok(overridden.some((error) => error.includes("job closure-tests: the step runs")), "a later RUST_MIN_STACK override is refused");
  const moved = mutated("      - name: Closure tests (the row's targets, workspace feature set)\n", "      - name: Closure tests (moved)\n");
  assert.ok(moved.some((error) => error.includes("job closure-tests: step")), "the rows' step is bound by name");
  const wrongMatrix = mutated(
    "      matrix: ${{ fromJSON(needs.changes.outputs.closure_test_matrix) }}\n",
    "      matrix: ${{ fromJSON(needs.changes.outputs.integration_matrix) }}\n",
  );
  assert.ok(wrongMatrix.some((error) => error.includes("its matrix is not")), "the closure-tests job runs the closure matrix");
  const wrongRestMatrix = mutated(
    "      matrix: ${{ fromJSON(needs.changes.outputs.closure_test_rest_matrix) }}\n",
    "      matrix: ${{ fromJSON(needs.changes.outputs.closure_test_matrix) }}\n",
  );
  assert.ok(wrongRestMatrix.some((error) => error.includes("job closure-tests-rest: its matrix is not")), "the rest wave runs the rest matrix");
  const runsOn =
    "    runs-on: ${{ github.event_name != 'pull_request' && fromJSON(vars.MEERKAT_CI_PUSH_RUNNER || '\"ubuntu-24.04\"') || 'ubuntu-24.04' }}\n";
  const otherRunner = mutated(
    `    if: \${{ needs.changes.result == 'success' && needs.changes.outputs.closure_test_first_count != '0' }}\n${runsOn}`,
    "    if: ${{ needs.changes.result == 'success' && needs.changes.outputs.closure_test_first_count != '0' }}\n    runs-on: ubuntu-22.04\n",
  );
  assert.ok(otherRunner.some((error) => error.includes("job closure-tests: it does not run on ubuntu-24.04")), "the job's runner is bound");
  // The line is bound whole: one that reads the push runner on a pull
  // request too would send a fork's code to it.
  const everyEvent = mutated(
    `    if: \${{ needs.changes.result == 'success' && needs.changes.outputs.closure_test_first_count != '0' }}\n${runsOn}`,
    "    if: ${{ needs.changes.result == 'success' && needs.changes.outputs.closure_test_first_count != '0' }}\n    runs-on: ${{ fromJSON(vars.MEERKAT_CI_PUSH_RUNNER || '\"ubuntu-24.04\"') }}\n",
  );
  assert.ok(everyEvent.some((error) => error.includes("job closure-tests: it does not run on ubuntu-24.04")), "a runner line that a pull request reads is refused");
  const rewired = mutated(
    "          TESTS: ${{ matrix.tests }}\n          PROFILE: ${{ matrix.profile }}\n",
    "          TESTS: ${{ matrix.packages }}\n          PROFILE: ${{ matrix.profile }}\n",
  );
  assert.ok(rewired.some((error) => error.includes("step env TESTS")), "the step reads each selection input from its own matrix field");
  const envSelection = mutated(
    "          BINARIES: ${{ matrix.binaries }}\n",
    "          BINARIES: ${{ matrix.binaries }}\n          NEXTEST_RUN_IGNORED: only\n",
  );
  assert.ok(envSelection.some((error) => error.includes("sets a NEXTEST_ variable")), "a NEXTEST_ variable in a bound job is refused");
}

// The hook's selection is read from the hook script, not copied: a changed
// hook filter changes what CI must cover, and a shape the model cannot read
// fails closed.
if (section()) {
  const hookText = readFileSync(resolve(root, HOOK_SCRIPT), "utf8");
  const hook = hookModel(hookText);
  assert.equal(hook.buildFilter, "kind(lib) or kind(test)");
  assert.deepEqual(hook.headCanonical, { package: "meerkat-mob", test: "cold_restart_mob_resume", features: ["test-support"], profile: "fast" });
  assert.equal(hook.e2eFast.binary, "e2e_fast_lane");
  assert.deepEqual(
    hook.lanes.map((lane) => [lane.label, lane.profile, lane.filter]),
    [
      ["workspace unit lane", "default", "kind(lib)"],
      ["workspace integration lane", "fast", "kind(test)"],
      ["e2e-fast lane", "default", "binary(e2e_fast_lane)"],
    ],
  );
  const plan = planFor(["Cargo.lock"]);
  assert.deepEqual(checkHookCoverage(plan, { hookText }).missing, []);
  const mutatedHook = (from, to) => {
    assert.equal(hookText.split(from).length, 2, `hook mutation anchor is unique: ${from}`);
    return hookText.replace(from, to);
  };
  // Widening only a lane's filter changes nothing (the build inventory lists
  // lib and test binaries); widening both makes bin tests hook coverage.
  const laneOnly = checkHookCoverage(plan, {
    hookText: mutatedHook("    -E 'kind(lib)' --no-tests=fail --no-fail-fast \\\n", "    -E 'kind(lib) or kind(bin)' --no-tests=fail --no-fail-fast \\\n"),
  });
  assert.deepEqual(laneOnly.missing, [], "a lane cannot run binaries the hook's build does not list");
  const widened = checkHookCoverage(plan, {
    hookText: mutatedHook("    -E 'kind(lib)' --no-tests=fail --no-fail-fast \\\n", "    -E 'kind(lib) or kind(bin)' --no-tests=fail --no-fail-fast \\\n")
      .replace("-E 'kind(lib) or kind(test)' >", "-E 'kind(lib) or kind(test) or kind(bin)' >"),
  });
  assert.ok(widened.missing.some((key) => key.includes("::bin::")), "a hook that also builds and runs bin tests needs rows for them");
  const otherLane = checkHookCoverage(plan, {
    hookText: mutatedHook("    -E 'binary(e2e_fast_lane)' --no-tests=fail --no-fail-fast \\\n", "    -E 'binary(e2e_system_lane)' --no-tests=fail --no-fail-fast \\\n"),
  });
  assert.ok(otherLane.missing.includes("meerkat-integration-tests::test::e2e_system_lane"), "a different e2e lane in the hook needs its row");
  assert.throws(
    () => checkHookCoverage(plan, { hookText: mutatedHook("    -E 'kind(lib)' --no-tests=fail --no-fail-fast \\\n", "    -E 'kind(lib) and not test(=slow)' --no-tests=fail --no-fail-fast \\\n") }),
    /cannot be decided per binary/,
    "a hook filter the model cannot decide per binary fails closed",
  );
  assert.throws(
    () => hookModel(mutatedHook("    -E 'kind(lib)' --no-tests=fail --no-fail-fast \\\n", "    -E 'kind(lib)' --no-tests=fail --no-fail-fast --run-ignored all \\\n")),
    /shape the coverage model does not read/,
    "a hook lane with an extra selection flag fails closed",
  );
}

// The matrices the closure-tests job and its rest wave run are the plan's
// rows, field by field, each row in its wave.
if (section()) {
  const plan = planFor(["crates/meerkat-mob/src/lib.rs"]);
  const github = run(["--format", "github", "--", "crates/meerkat-mob/src/lib.rs"]);
  assert.equal(github.status, 0, github.stderr);
  const lines = Object.fromEntries(github.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  const inWave = (names) => plan.closure_test_rows.filter((row) => names.includes(row.name));
  const rowsOf = (key) => JSON.parse(lines[key]).include.filter((row) => row.name !== "none");
  assert.deepEqual(
    [...rowsOf("closure_test_matrix"), ...rowsOf("closure_test_rest_matrix")],
    [...inWave(plan.waves.closure_tests.first), ...inWave(plan.waves.closure_tests.rest)].map((row) => ({
      name: row.name,
      packages: row.package_flags,
      tests: row.test_flags,
      profile: row.profile,
      filter: row.filter ?? "",
      binaries: row.binaries.join(" "),
      no_tests: row.no_tests,
      rust_min_stack: String(row.rust_min_stack),
      partition: row.partition ?? "",
    })),
  );
}

// The filter subset and the profiles: ci-integration selects exactly fast's
// binaries; ci-pr and ci-unit select every binary (nextest's `inherits`
// does not carry a default-filter); a test() predicate cannot be decided per
// binary and is refused rather than guessed.
if (section()) {
  const nextest = readFileSync(resolve(root, ".config/nextest.toml"), "utf8");
  assert.equal(profileFilter(nextest, "ci-integration"), profileFilter(nextest, "fast"));
  assert.equal(profileFilter(nextest, "ci-pr"), "all()");
  assert.equal(profileFilter(nextest, "ci-unit"), "all()");
  const fast = parseFilter(profileFilter(nextest, "fast"));
  assert.equal(fast({ kind: "test", binary: "e2e_fast_lane", package: "meerkat-integration-tests" }), false);
  assert.equal(fast({ kind: "test", binary: "phase1_wiring", package: "meerkat-integration-tests" }), true);
  const both = parseFilter("kind(test) & (binary(=a) | package(b))");
  assert.equal(both({ kind: "test", binary: "a", package: "x" }), true);
  assert.equal(both({ kind: "lib", binary: "a", package: "x" }), false);
  assert.equal(both({ kind: "test", binary: "c", package: "b" }), true);
  assert.throws(() => parseFilter("test(=foo)"), /cannot be decided per binary/);
  assert.throws(() => parseFilter("binary(~e2e)"), /unsupported name matcher/);
  assert.throws(() => profileFilter(nextest, "no-such-profile"));
}

// featureClosure infers the features of a package-scoped build (HeadCanonical's
// own command, any package-scoped row the checker reads). That inference must
// never claim a feature Cargo does not enable in a package-scoped build.
if (section()) {
  const metadata = readMetadata();
  const packages = workspacePackages(metadata);
  const unified = workspaceFeatures(metadata, packages);
  for (const pkg of packages) {
    const defaults = Object.hasOwn(pkg.features ?? {}, "default") ? ["default"] : [];
    const inferred = featureClosure(pkg, new Set(defaults));
    const tree = spawnSync(
      join(root, "scripts/repo-cargo"),
      ["tree", "-p", pkg.name, "--depth", "0", "-e", "normal,build,dev", "--prefix", "none", "-f", "{p}|{f}"],
      { cwd: root, encoding: "utf8" },
    );
    assert.equal(tree.status, 0, `cargo tree -p ${pkg.name}: ${tree.stderr}`);
    const first = tree.stdout.split("\n")[0];
    const actual = new Set(first.slice(first.indexOf("|") + 1).split(",").filter(Boolean));
    for (const feature of inferred) {
      assert.ok(actual.has(feature), `${pkg.name}: inferred default feature ${feature} is enabled by Cargo`);
      assert.ok(unified.get(pkg.name).has(feature), `${pkg.name}: ${feature} is in the workspace set`);
    }
  }
}

// Connect's default test lane uses the native setup host. Check the embedded
// library separately, excluding test-only host fixtures. Connect gates its
// Forge module on the setup feature, so check the root feature set too.
if (section()) {
  const tree = spawnSync(
    join(root, "scripts/repo-cargo"),
    ["tree", "--locked", "-p", "meerkat-connect", "--no-default-features", "-e", "normal,build", "--prefix", "none", "-f", "{p}|{f}"],
    { cwd: root, encoding: "utf8" },
  );
  assert.equal(tree.status, 0, `embedded Connect dependency tree: ${tree.stderr}`);
  assert.match(tree.stdout, /^meerkat-connect .+\|$/m, "embedded Connect enables no setup features");
  assert.doesNotMatch(tree.stdout, /^(?:meerkat-meta|toolkit-mobkit|meerkat-forge) /m, "embedded Connect builds without Meta or Forge");
  const mcp = spawnSync(
    join(root, "scripts/repo-cargo"),
    ["tree", "--locked", "-p", "meerkat-connect", "--no-default-features", "--features", "mcp-host", "-e", "normal,build", "--prefix", "none", "-f", "{p}|{f}"],
    { cwd: root, encoding: "utf8" },
  );
  assert.equal(mcp.status, 0, `MCP host dependency tree: ${mcp.stderr}`);
  assert.match(mcp.stdout, /^meerkat-connect .+\|mcp-host$/m, "only the MCP host feature is enabled");
  assert.match(mcp.stdout, /^meerkat-mcp /m, "Core provides the MCP router");
  assert.doesNotMatch(mcp.stdout, /^(?:meerkat-meta|toolkit-mobkit|meerkat-forge) /m, "MCP host builds without Meta or Forge");
  const meta = spawnSync(
    join(root, "scripts/repo-cargo"),
    ["tree", "--locked", "-p", "meerkat-connect", "--no-default-features", "--features", "meta-host", "-e", "normal,build", "--prefix", "none", "-f", "{p}|{f}"],
    { cwd: root, encoding: "utf8" },
  );
  assert.equal(meta.status, 0, `Meta host dependency tree: ${meta.stderr}`);
  assert.match(meta.stdout, /^meerkat-connect .+\|mcp-host,meta-host,public-mcp$/m, "Meta host includes only the reviewed MCP adapters");
  assert.match(meta.stdout, /^meerkat-meta /m, "Meta provides the session hook");
  assert.doesNotMatch(meta.stdout, /^(?:toolkit-mobkit|meerkat-forge) /m, "Meta host needs no setup adapter");
}

// The job's runtime check: nextest must list exactly the planned binaries,
// and no test of theirs may be filtered out by a profile.
if (section()) {
  const verifier = resolve(here, "ci-verify-row-binaries.mjs");
  const scratch = mkdtempSync(join(tmpdir(), "ci-verify-row-binaries-"));
  const verify = (suites, expected) => {
    const listPath = join(scratch, "list.json");
    writeFileSync(listPath, JSON.stringify({ "rust-suites": suites }));
    return spawnSync("node", [verifier, listPath, ...expected], { encoding: "utf8" });
  };
  const suite = (testcases, status = "listed") => ({ status, testcases });
  const match = { "filter-match": { status: "matches" } };
  const ignored = { "filter-match": { status: "mismatch", reason: "ignored" } };
  const defaultFiltered = { "filter-match": { status: "mismatch", reason: "default-filter" } };
  try {
    const lib = "meta-store-conformance";
    assert.equal(closureNoTests([lib, "p"]), "fail");
    assert.equal(closureNoTests([LIVE_ROUNDTRIP]), "warn");
    assert.equal(verify({ p: suite({}) }, ["p"]).status, 1);
    assert.equal(verify({ p: suite({ t: ignored }) }, ["p"]).status, 1);
    assert.equal(verify({ [lib]: suite({}), p: suite({}) }, [lib, "p"]).status, 1);
    for (const invalid of [suite({ t: match }), suite({ t: ignored }), { status: "listed" }, suite({}, "skipped")]) {
      assert.equal(verify({ [lib]: invalid }, ["--empty-units", lib]).status, 1);
    }
    assert.equal(verify({ [lib]: suite({}), p: suite({}) }, ["--empty-units", lib]).status, 1);
    const live = { live_embedded_min_roundtrip: ignored, live_runtime_backed_min_roundtrip: ignored };
    const checked = verify({ [LIVE_ROUNDTRIP]: suite(live) }, [LIVE_ROUNDTRIP]);
    assert.equal(checked.status, 0, checked.stderr);
    assert.match(checked.stdout, /0 selected by plan .*2 ignored/);
    for (const invalid of [{}, { ...live, extra: ignored }, { one: ignored, two: ignored }]) {
      assert.equal(verify({ [LIVE_ROUNDTRIP]: suite(invalid) }, [LIVE_ROUNDTRIP]).status, 1);
    }
    assert.equal(verify({ "p::a": suite({ t1: match, t2: ignored }), p: suite({ t3: match }) }, ["p::a", "p"]).status, 0);
    assert.equal(verify({ "p::a": suite({ t1: match }) }, ["p::a", "p::b"]).status, 1, "a missing binary fails");
    assert.equal(verify({ "p::a": suite({ t1: match }), "q::a": suite({ t1: match }) }, ["p::a"]).status, 1, "an extra binary fails");
    assert.equal(
      verify({ "p::a": suite({ t1: match }), q: suite({ t1: { "filter-match": { status: "mismatch", reason: "expression" } } }), r: suite({}, "skipped") }, ["p::a"]).status,
      0,
      "a listed binary none of whose tests are selected (another member's lib under --workspace) passes",
    );
    assert.equal(verify({ "p::a": suite({ t1: defaultFiltered }) }, ["p::a"]).status, 1, "a profile-filtered test fails");
    assert.equal(verify({ "p::a": suite({}, "skipped") }, ["p::a"]).status, 1, "a skipped binary fails");
    // A partitioned row leaves its other partitions' tests to its sibling
    // rows, and only a row that names its partition may.
    const otherPartition = { "filter-match": { status: "mismatch", reason: "partition" } };
    const partitioned = verify({ "p::a": suite({ t1: match, t2: otherPartition }) }, ["--partition", "count:1/2", "p::a"]);
    assert.equal(partitioned.status, 0, partitioned.stderr);
    assert.match(partitioned.stdout, /1 in the other partitions of count:1\/2/);
    assert.equal(verify({ "p::a": suite({ t1: match, t2: otherPartition }) }, ["p::a"]).status, 1, "an unnamed partition fails");
    assert.equal(
      verify({ "p::a": suite({ t1: otherPartition }) }, ["--partition", "count:2/2", "p::a"]).status,
      1,
      "a partition that selects nothing fails",
    );
    assert.equal(
      verify({ "p::a": suite({ t1: match, t2: defaultFiltered }) }, ["--partition", "count:1/2", "p::a"]).status,
      1,
      "a partitioned row still fails a profile-filtered test",
    );
    assert.equal(verify({ "p::a": suite({ t1: match }) }, ["--partition", "hash:1/2", "p::a"]).status, 2, "only count partitions");
    // A test HOSTED_RUNNER_EXCLUDED_TESTS lists is left out of its binary's
    // row by the row's filter: only such a test may be, and it must be.
    const [{ binary, tests: listed }] = HOSTED_RUNNER_EXCLUDED_TESTS;
    const [first] = listed;
    const byExpression = { "filter-match": { status: "mismatch", reason: "expression" } };
    const plannedOut = Object.fromEntries(listed.map((name) => [name, byExpression]));
    const leftOut = verify({ [binary]: suite({ another_test: match, ...plannedOut }) }, [binary]);
    assert.equal(leftOut.status, 0, leftOut.stderr);
    assert.match(leftOut.stdout, new RegExp(`${listed.length} left out as HOSTED_RUNNER_EXCLUDED_TESTS lists`));
    assert.equal(
      verify({ [binary]: suite({ another_test: byExpression, ...plannedOut }) }, [binary]).status,
      1,
      "a test the list does not name may not be filtered out",
    );
    assert.equal(
      verify({ [binary]: suite({ another_test: match, ...plannedOut, [first]: match }) }, [binary]).status,
      1,
      "a listed test that is still selected fails",
    );
    const { [first]: _gone, ...renamed } = plannedOut;
    assert.equal(
      verify({ [binary]: suite({ another_test: match, ...renamed }) }, [binary]).status,
      1,
      "a listed test its binary no longer has fails",
    );
    assert.equal(verify({ "p::a": suite({ t1: match, [first]: byExpression }) }, ["p::a"]).status, 1, "the list is per binary");
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

// Products (ci/products.json). A change inside a product's root plans that
// product's rows and its dependents' and none of Core's: no Core package,
// no Core guard lane, feature suite or whole-workspace unit sweep, no
// whole-checkout reader. Rows never mix products. A product with a changed
// package gets its published-floor check; a Core change reaching a product
// only through the closure gives that product a downstream type-check row,
// or leaves it to the push when meerkat-mob's build is invalidated.
if (section()) {
  const productOf = (plan, name) => plan.package_model[name].product;
  const productNames = PRODUCTS.map((product) => product.name).filter((name) => name !== CORE);
  const members = (plan, product) => Object.keys(plan.package_model).filter((name) => productOf(plan, name) === product);
  const assertNoCore = (plan, label) => {
    for (const name of [...plan.packages, ...plan.closure, ...plan.test_scope]) {
      assert.notEqual(productOf(plan, name), CORE, `${label}: ${name} is Core's`);
    }
    for (const shard of [...plan.shards, ...plan.main_unit_shards, ...plan.main_feature_unit_shards]) {
      assert.notEqual(shard.product, CORE, `${label}: ${shard.name} is a Core row`);
    }
    assert.deepEqual(plan.main_archive_builds, [], `${label}: no Core archive build`);
    assert.equal(plan.core_changed, false, `${label}: no Core lane`);
    assert.equal(plan.governed_jsonl, false, `${label}: no governed JSONL`);
    assert.equal(plan.mcp_confinement_positive, false, `${label}: no confinement lane`);
    assert.deepEqual(plan.feature_check_jobs, [], `${label}: no Core feature check`);
    assert.equal(plan.wasm, false, `${label}: no wasm check`);
    assert.equal(plan.sdk_host, false, `${label}: no Core SDK suite`);
  };
  const assertRowsSingleProduct = (plan, label) => {
    for (const row of [...plan.shards, ...plan.unit_shards, ...plan.main_unit_shards, ...plan.closure_test_rows]) {
      const products = new Set(row.packages.map((name) => productOf(plan, name)));
      assert.equal(products.size, 1, `${label}: ${row.name} mixes products ${[...products].join(", ")}`);
      assert.equal(row.product, [...products][0], `${label}: ${row.name} names its product`);
    }
    // The rustdoc rows: Core's selection, or `-p` each of one product's
    // packages in the closure. A product's rows together hold exactly its
    // part of the closure; no row holds a bin name twice (Cargo refuses to
    // document two bins of one name at once), and a product's later row
    // starts with a package whose bin an earlier row holds, so it splits
    // only for that; every row's key is its own. Core's row runs both
    // legs, a product's row the all-features leg only.
    const binNames = (name) =>
      WORKSPACE_BY_NAME.get(name).targets.filter((target) => target.kind.includes("bin")).map((target) => target.name);
    const productRows = new Map();
    for (const row of plan.rustdoc_rows) {
      if (row.product === CORE) {
        assert.equal(row.flags, SELECTIONS.selections.get(CORE).flags, `${label}: Core's rustdoc row selects Core's members`);
        assert.deepEqual(row.features, ["default", "all"], `${label}: Core's rustdoc row runs both legs`);
        continue;
      }
      assert.deepEqual(row.features, ["all"], `${label}: rustdoc row ${row.name} runs the all-features leg only`);
      const names = row.flags.split(" ").filter((token) => token !== "-p");
      assert.equal(row.flags, names.map((name) => `-p ${name}`).join(" "), `${label}: rustdoc row ${row.name} is \`-p\` each`);
      const bins = names.flatMap(binNames);
      assert.equal(new Set(bins).size, bins.length, `${label}: rustdoc row ${row.name} documents a bin name twice (${bins.join(", ")})`);
      const earlier = productRows.get(row.product) ?? [];
      for (const prior of earlier) {
        assert.ok(
          binNames(names[0]).some((bin) => prior.bins.has(bin)),
          `${label}: rustdoc row ${row.name} splits from ${prior.name} without a bin name in common`,
        );
      }
      productRows.set(row.product, [...earlier, { name: row.name, names, bins: new Set(bins) }]);
    }
    for (const product of new Set(plan.closure.map((name) => productOf(plan, name)))) {
      if (product === CORE || !plan.rustdoc) continue;
      assert.deepEqual(
        (productRows.get(product) ?? []).flatMap((row) => row.names).sort(),
        plan.closure.filter((name) => productOf(plan, name) === product).sort(),
        `${label}: ${product}'s rustdoc rows document exactly its part of the closure`,
      );
    }
    const keys = plan.rustdoc_rows.map((row) => row.key);
    assert.equal(new Set(keys).size, keys.length, `${label}: every rustdoc row has a key of its own (${keys.join(", ")})`);
  };
  const workspacePlan = planFor(["Cargo.toml"]);
  for (const product of productNames) {
    const owned = members(workspacePlan, product);
    if (owned.length === 0) continue;
    // The product's package with the widest build closure.
    const [pkg] = [...owned].sort(
      (a, b) => workspacePlan.package_model[b].dependency_closure - workspacePlan.package_model[a].dependency_closure || a.localeCompare(b),
    );
    const productRoot = PRODUCTS.find((entry) => entry.name === product).root;
    const libPath = `${productRoot}/crates/${pkg}/src/lib.rs`;
    const changed = existsSync(resolve(root, libPath)) ? libPath : `${productRoot}/crates/${pkg}/src/main.rs`;
    for (const event of ["pull_request", "push"]) {
      const plan = planFor([changed], ["--event", event]);
      const label = `${product} ${event} (${changed})`;
      assert.equal(plan.rust_changed, true, `${label}: a product Rust change is build-relevant`);
      assert.equal(plan.mode, "packages", `${label}: never the whole workspace`);
      assertNoCore(plan, label);
      assertRowsSingleProduct(plan, label);
      assert.deepEqual(plan.products.changed, [product], `${label}: the product is named`);
      assert.ok(plan.products.floor_checks.includes(product), `${label}: the product's floor check runs`);
      assert.deepEqual(plan.reader_rows, [], `${label}: no Core reader row`);
      if (event === "push") {
        // A product can have dependents in another product. In particular,
        // Connect's optional meerkat-mobkit dependency names meerkat-meta.
        // Check against the workspace edges independently of the plan so
        // dropping a dependent from both closure and docs still fails.
        const dependents = new Set([pkg]);
        for (const upstream of dependents) {
          for (const member of WORKSPACE_BY_NAME.values()) {
            if (member.dependencies.some((dep) => dep.source === null && dep.name === upstream)) {
              dependents.add(member.name);
            }
          }
        }
        assert.deepEqual([...plan.closure].sort(), [...dependents].sort(), `${label}: the exact reverse dependencies`);
        const reached = productNames.filter((owner) => members(plan, owner).some((name) => dependents.has(name)));
        assert.deepEqual(
          [...new Set(plan.rustdoc_rows.map((row) => row.product))],
          reached,
          `${label}: rustdoc covers each reached product and no other`,
        );
        assert.deepEqual(
          unitLanesOf(plan.main_unit_shards, label).flatMap((shard) => shard.packages).sort(),
          [...plan.closure].sort(),
          `${label}: the main unit sweep covers the product's closure only`,
        );
        // The feature suites of the closure's packages, and only those, each
        // on its product's test stack.
        assert.deepEqual(
          unitPartLanes(plan.main_feature_unit_shards, label).map((row) => row.package_flags).sort(),
          FEATURE_UNIT_SUITES.filter((suite) => plan.closure.includes(suite.package))
            .map((suite) => featureSuiteFlags(suite)).sort(),
          `${label}: the feature suites of the product's closure`,
        );
        for (const row of plan.main_feature_unit_shards) {
          const owner = productOf(plan, row.packages[0]);
          assert.equal(row.product, owner, `${label}: ${row.name} names its product`);
          const stack = PRODUCTS.find((entry) => entry.name === owner)?.testStack ?? null;
          if (stack) assert.equal(row.rust_min_stack, stack, `${label}: ${row.name} runs on ${owner}'s test stack`);
        }
        // A binary no hosted runner can judge gets no row and is named.
        for (const { binary } of HOSTED_RUNNER_EXCLUDED_BINARIES) {
          const inScope = plan.test_scope.includes(binary.split("::")[0]);
          assert.equal(
            plan.hosted_runner_excluded.some((entry) => entry.binary === binary),
            inScope,
            `${label}: ${binary} is named exactly when its package is in the test scope`,
          );
          assert.ok(
            !plan.closure_test_rows.some((row) => row.binaries.includes(binary)),
            `${label}: no closure-tests row runs ${binary}`,
          );
        }
        // A test no hosted runner can run is named with its reason, and the
        // row that holds its binary runs the binary without it.
        for (const entry of HOSTED_RUNNER_EXCLUDED_TESTS) {
          const inScope = plan.test_scope.includes(entry.binary.split("::")[0]);
          assert.equal(
            plan.hosted_runner_excluded_tests.some((named) => named.binary === entry.binary && named.reason === entry.reason),
            inScope,
            `${label}: ${entry.binary}'s excluded tests are named exactly when its package is in the test scope`,
          );
          const holders = plan.closure_test_rows.filter((row) => row.binaries.includes(entry.binary));
          assert.equal(holders.length, inScope ? 1 : 0, `${label}: one closure-tests row holds ${entry.binary}`);
          for (const row of holders) {
            assert.equal(
              row.filter,
              excludedTestsFilter(row.binaries, plan.hosted_runner_excluded_tests),
              `${label}: ${row.name} leaves ${entry.binary}'s excluded tests out`,
            );
            for (const test of entry.tests) {
              assert.ok(row.filter.includes(`binary_id(${entry.binary}) & (`) && row.filter.includes(`test(=${test})`), `${label}: ${row.name} leaves ${test} out`);
            }
          }
        }
        for (const row of plan.closure_test_rows) {
          if (row.lane === "tests" && !row.binaries.some((binary) => HOSTED_RUNNER_EXCLUDED_TESTS.some((entry) => entry.binary === binary))) {
            assert.equal(row.filter, undefined, `${label}: ${row.name} filters no test`);
          }
        }
        assert.equal(plan.deferred_to_push, null);
      } else {
        assert.equal(plan.deferred_to_push.governed_jsonl, false, `${label}: leaves no Core guard lane to the push`);
        assert.equal(plan.deferred_to_push.mcp_confinement_positive, false, `${label}: leaves no Core guard lane to the push`);
      }
    }
  }
  // An unowned Rust path inside a product root (an example outside the crate
  // directories) selects that product's packages, not the whole workspace.
  for (const product of PRODUCTS.filter((entry) => entry.name !== CORE)) {
    const plan = planFor([`${product.root}/examples/unowned-selftest/main.rs`], ["--event", "pull_request"]);
    const owned = members(plan, product.name);
    if (owned.length === 0) continue;
    assert.equal(plan.mode, "packages", `${product.name}: an unowned product Rust path stays inside the product`);
    assert.deepEqual(plan.packages, owned.sort(), `${product.name}: every package of the product`);
    assert.match(plan.products.escalations[product.name], /Rust path outside any /);
    assertNoCore(plan, `${product.name} unowned path`);
    // The product's own build configuration does the same.
    const config = planFor([`${product.root}/clippy.toml`], ["--event", "pull_request"]);
    assert.deepEqual(config.packages, owned.sort(), `${product.name}: its clippy.toml selects its packages`);
    assertNoCore(config, `${product.name} clippy.toml`);
  }
  // A non-Rust product path plans no Rust lane; Connect's selects its checks.
  for (const product of PRODUCTS.filter((entry) => entry.name !== CORE)) {
    const plan = planFor([`${product.root}/docs/selftest-only.md`], ["--event", "pull_request"]);
    assert.equal(plan.rust_changed, false, `${product.name} docs: no Rust lane`);
    assert.deepEqual(plan.products.changed, [product.name]);
    assert.deepEqual(plan.reader_packages, [], `${product.name} docs: the whole-checkout readers leave product roots alone`);
    assert.deepEqual(plan.products.lanes, product.name === "connect" ? ["connect_checks"] : [], `${product.name} docs lanes`);
    assert.deepEqual(plan.products.floor_checks, [], `${product.name} docs: no floor check`);
  }
  // Connect's TypeScript SDK links the Core and Meta TypeScript SDKs of the
  // same commit, so a change to either selects Connect's checks.
  for (const path of ["sdks/typescript/src/selftest-only.ts", "meta/sdk/typescript/src/selftest-only.ts"]) {
    const plan = planFor([path], ["--event", "pull_request"]);
    assert.deepEqual(plan.products.lanes, ["connect_checks"], `${path} selects Connect's checks`);
  }
  // A Core change outside meerkat-mob's build that reaches a product gives
  // it one downstream type-check row (every target); one that invalidates
  // meerkat-mob's build leaves it to the push; neither runs a floor check.
  {
    const outside = planFor(["crates/meerkat-mob-mcp/src/lib.rs"], ["--event", "pull_request"]);
    const downstream = outside.shards.filter((shard) => shard.downstream);
    const reached = productNames.filter((product) => outside.closure.some((name) => productOf(outside, name) === product));
    assert.ok(reached.length > 0, "meerkat-mob-mcp reaches a product");
    assert.deepEqual(downstream.map((shard) => shard.product).sort(), [...reached].sort(), "one downstream row per reached product");
    for (const shard of downstream) {
      assert.equal(shard.targets, "--all-targets", `${shard.name} lints every target`);
      assert.match(shard.name, /^downstream /);
    }
    assert.deepEqual(outside.products.floor_checks, [], "published Core did not change: no floor check");
    assertRowsSingleProduct(outside, "mob-mcp pull request");
    const invalidating = planFor(["crates/meerkat-core/src/lib.rs"], ["--event", "pull_request"]);
    assert.deepEqual(invalidating.shards.filter((shard) => shard.downstream), [], "no downstream row when meerkat-mob's build is invalidated");
    assert.deepEqual(invalidating.deferred_to_push.downstream_type_check.sort(), [...reached].sort(), "the push type-checks them");
    assert.match(
      run(["--format", "github", "--event", "pull_request", "--", "crates/meerkat-core/src/lib.rs"]).stdout,
      /^deferred_to_push=.*the downstream type-check of .* \(mob chain invalidated\)$/m,
    );
    const push = planFor(["crates/meerkat-core/src/lib.rs"], ["--event", "push"]);
    assert.equal(push.core_changed, true);
    for (const product of reached) {
      assert.ok(push.closure.some((name) => productOf(push, name) === product), `the push's closure holds ${product}`);
    }
    // A product's docs link into Core's items: the push documents Core's
    // members and, in rows of its own, every product the change reaches.
    const pushReached = productNames.filter((product) => product !== CORE && push.closure.some((name) => productOf(push, name) === product));
    assert.ok(pushReached.length > 0, "meerkat-core reaches a product");
    assert.deepEqual(
      [...new Set(push.rustdoc_rows.map((row) => row.product))],
      [CORE, ...pushReached],
      "the meerkat-core push documents Core and each product it reaches",
    );
    assertRowsSingleProduct(push, "meerkat-core push");
    // Two packages of one product with a bin of one name are documented in
    // different rows: the all-features leg builds both bins.
    const binsOf = (name) =>
      WORKSPACE_BY_NAME.get(name).targets.filter((target) => target.kind.includes("bin")).map((target) => target.name);
    const sharedBin = push.closure.flatMap((first, index) =>
      push.closure.slice(index + 1)
        .filter((second) => productOf(push, first) === productOf(push, second) && productOf(push, first) !== CORE)
        .filter((second) => binsOf(first).some((bin) => binsOf(second).includes(bin)))
        .map((second) => [first, second]));
    for (const [first, second] of sharedBin) {
      const rowOf = (name) =>
        push.rustdoc_rows.find((row) => row.product !== CORE && row.flags.split(" ").includes(name))?.key;
      assert.ok(rowOf(first) && rowOf(second), `${first} and ${second} are documented`);
      assert.notEqual(rowOf(first), rowOf(second), `${first} and ${second} share a bin name and a rustdoc row`);
    }
  }
  // The root manifest and lock feed every floor check; a global path that
  // changes no product's published dependencies (the Makefile) runs none.
  {
    const lock = planFor(["Cargo.toml"], ["--event", "pull_request"]);
    assert.deepEqual(lock.products.floor_checks, productNames.filter((product) => members(lock, product).length > 0));
    const make = planFor(["Makefile"], ["--event", "pull_request"]);
    assert.equal(make.mode, "workspace");
    assert.deepEqual(make.products.floor_checks, []);
    const github = run(["--format", "github", "--event", "pull_request", "--", "Cargo.toml"]);
    assert.equal(github.status, 0, github.stderr);
    const out = Object.fromEntries(github.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
    assert.equal(out.floor_check_count, String(lock.products.floor_checks.length));
    assert.deepEqual(JSON.parse(out.floor_check_matrix).include.map((row) => row.product), lock.products.floor_checks);
    assert.equal(out.core_changed, "true");
    // A pull request leaves the rustdoc lane to the push: its matrix output
    // is the placeholder the job's fromJSON needs.
    assert.equal(out.rustdoc, "false");
    assert.deepEqual(JSON.parse(out.rustdoc_matrix).include.map((leg) => leg.name), ["none"]);
    const pushOut = Object.fromEntries(
      run(["--format", "github", "--event", "push", "--", "Cargo.toml"]).stdout.trim().split("\n")
        .map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]),
    );
    // One matrix entry per row and leg: Core's members with default features
    // and with --all-features, every product's rows with --all-features.
    const legs = JSON.parse(pushOut.rustdoc_matrix).include;
    const coreLegs = legs.filter((leg) => leg.product === CORE);
    assert.deepEqual(coreLegs.map((leg) => leg.features), ["default", "all"], "Core's members are documented in both legs");
    for (const leg of coreLegs) {
      assert.match(leg.flags, /^--workspace( --exclude \S+)+$/, "the rustdoc lane documents Core's members");
    }
    const productLegs = legs.filter((leg) => leg.product !== CORE);
    assert.deepEqual(
      [...new Set(productLegs.map((leg) => leg.product))],
      productNames.filter((product) => members(lock, product).length > 0),
      "and every product, in rows of its own, on a whole-workspace push",
    );
    assert.deepEqual(
      [...new Set(productLegs.map((leg) => leg.features))],
      ["all"],
      "a product's rows run the all-features leg only",
    );
    assert.equal(new Set(legs.map((leg) => `${leg.key} ${leg.features}`)).size, legs.length, "every leg names its own artifacts");
  }
}

// Test features. No dev-dependency turns a member's test features on (its
// [package.metadata.meerkat.standalone-tests] features and `workspace-tests`
// when it declares that feature): every row that builds a member's test
// targets passes them, bare beside a single package with a bare list and
// named by package otherwise, and the workspace's test aliases pass Core's.
if (section()) {
  const pkg = (name, features, standalone = null) => ({
    name,
    features: Object.fromEntries(features.map((feature) => [feature, []])),
    ...(standalone ? { metadata: { meerkat: { "standalone-tests": { features: standalone } } } } : {}),
  });
  const byName = new Map([
    ["alpha", pkg("alpha", ["workspace-tests", "x"])],
    ["beta", pkg("beta", ["test-support", "y"], ["test-support"])],
    ["gamma", pkg("gamma", ["z"])],
  ]);
  assert.equal(withTestFeatures("-p alpha", byName), "-p alpha --features workspace-tests");
  assert.equal(withTestFeatures("-p alpha --features x", byName), "-p alpha --features x,workspace-tests");
  assert.equal(withTestFeatures("-p beta --features test-support", byName), "-p beta --features test-support", "a feature the row names is not repeated");
  assert.equal(withTestFeatures("-p gamma --features z", byName), "-p gamma --features z", "a member without test features is unchanged");
  assert.equal(
    withTestFeatures("-p alpha -p beta -p gamma", byName),
    "-p alpha -p beta -p gamma --features alpha/workspace-tests,beta/test-support",
    "several packages name each feature by its package",
  );
  assert.equal(
    withTestFeatures("-p beta --no-default-features --features beta/y", byName),
    "-p beta --no-default-features --features beta/y,beta/test-support",
    "a list already named by package keeps that spelling",
  );
  assert.throws(() => withTestFeatures("--workspace", byName), /withTestFeatures does not read/);
  assert.throws(() => withTestFeatures("-p delta", byName), /unknown package delta/);
  assert.throws(
    () => withTestFeatures("-p beta", new Map([["beta", pkg("beta", ["y"], ["test-support"])]])),
    /standalone-tests feature test-support is not declared/,
  );
  assert.throws(
    () => withTestFeatures("-p alpha", new Map([["alpha", pkg("alpha", ["workspace-tests"], ["workspace-tests"])]])),
    /must not include workspace-tests/,
  );

  // Ordinary test rows pass their members' test features. The two isolated
  // no-op probes intentionally override them and are pinned separately below.
  const whole = run(["--format", "json", "--event", "push"]);
  assert.equal(whole.status, 0, whole.stderr);
  const plan = JSON.parse(whole.stdout);
  assert.equal(plan.mode, "workspace");
  const withFeatures = [
    ...plan.main_unit_shards,
    ...plan.main_feature_unit_shards,
    ...plan.main_archive_builds,
    ...plan.integration_suites.filter((row) => !row.transition_exclusivity_mode),
    ...plan.reader_rows,
  ];
  assert.ok(withFeatures.length > 0, "the push has package-scoped test rows");
  for (const row of withFeatures) {
    assert.equal(testRowFlags(row.package_flags), row.package_flags, `${row.name} passes its members' test features`);
  }
  assert.ok(
    plan.main_unit_shards.some((row) => row.package_flags === testRowFlags("-p meerkat-rpc") && testRowFlags("-p meerkat-rpc") !== "-p meerkat-rpc"),
    "meerkat-rpc's own unit row passes `workspace-tests`",
  );
  const core = SELECTIONS.selections.get(CORE);
  assert.notEqual(core.testFlags, core.flags, "Core's members have test features");
  for (const row of plan.closure_test_rows.filter((candidate) => candidate.product === CORE && candidate.package_flags.startsWith("--workspace"))) {
    assert.equal(row.package_flags, core.testFlags, `${row.name} selects Core with its members' test features`);
  }
  // A build of no test target (the rustdoc lane) selects Core without them.
  assert.equal(
    plan.rustdoc_rows.find((row) => row.product === CORE)?.flags,
    core.flags,
    "the rustdoc lane passes no test feature",
  );

  // The workspace's test aliases (no package flag: Core's default members)
  // pass exactly Core's test features.
  const config = readFileSync(resolve(root, ".cargo/config.toml"), "utf8");
  const coreFeatures = core.testArgs.slice(core.args.length);
  assert.equal(coreFeatures[0], "--features");
  for (const alias of ["fast", "rct", "unit", "int"]) {
    const entry = config.match(new RegExp(`^${alias} = (\\[[\\s\\S]*?\\]|"[^"]*")$`, "m"));
    assert.ok(entry, `.cargo/config.toml defines the ${alias} alias`);
    const words = entry[1].startsWith("[")
      ? [...entry[1].matchAll(/"([^"]*)"/g)].map((match) => match[1])
      : entry[1].slice(1, -1).split(/\s+/);
    const at = words.indexOf("--features");
    assert.ok(at >= 0 && words.indexOf("--features", at + 1) < 0, `the ${alias} alias passes one --features list`);
    assert.equal(words[at + 1], coreFeatures[1], `the ${alias} alias passes exactly Core's test features`);
  }
}

// The facade's MCP service-secret owner updates
// (mcp_service_secrets::tests::owner_updates, a module compiled only with
// session-store and local-authorization) run per change: in the facade's
// own unit row on a pull request that changes the facade, and in main-unit's
// facade row on every push that reaches Core. Both rows pass the facade's
// test features, which hold both; a row without one compiles the module out,
// and then only nightly's workspace unit lane ran it.
if (section()) {
  const source = readFileSync(resolve(root, "crates/meerkat/src/mcp_service_secrets/tests.rs"), "utf8");
  const gate = source.match(/#\[cfg\((all\([^\n]*\))\)\]\nmod owner_updates \{/);
  assert.ok(gate, "mcp_service_secrets::tests holds the owner_updates module behind one cfg line");
  const gated = [...gate[1].matchAll(/feature = "([^"]+)"/g)].map((match) => match[1]).sort();
  assert.deepEqual(gated, ["local-authorization", "session-store"], "the owner_updates module's features");
  const featuresOf = (flags) => {
    const words = flags.split(/\s+/);
    const at = words.indexOf("--features");
    return at < 0 ? [] : words[at + 1].split(",");
  };
  const enables = (row, feature) => featuresOf(row.package_flags).some((entry) => entry === feature || entry === `meerkat/${feature}`);
  const pullRequest = planFor(["crates/meerkat/src/mcp_service_secrets.rs"], ["--event", "pull_request"]);
  const facadeRow = pullRequest.unit_shards.find((row) => row.packages.includes("meerkat"));
  assert.ok(facadeRow, "a pull request that changes the facade runs the facade's unit row");
  assert.match(facadeRow.targets, /--lib\b/, "the facade's unit row runs its lib tests");
  const push = planFor(["crates/meerkat-core/src/lib.rs"], ["--event", "push"]);
  const mainRow = push.main_unit_shards.find((row) => row.packages.includes("meerkat"));
  assert.ok(mainRow, "a push that reaches Core runs the facade's lib tests in main-unit");
  assert.match(mainRow.targets, /--lib\b/, "main-unit's facade row runs its lib tests");
  for (const feature of gated) {
    assert.ok(enables(facadeRow, feature), `the facade's pull-request unit row enables ${feature}: ${facadeRow.package_flags}`);
    assert.ok(enables(mainRow, feature), `main-unit's facade row enables ${feature}: ${mainRow.package_flags}`);
  }
}

// Every planned row names its product in row_products, the gate's product
// evidence (scripts/ci-product-evidence.mjs): a Core change, each product's
// own change and the whole workspace, on a push. A row without one would
// keep every release on the whole-run requirement; the lists hold every row.
if (section()) {
  for (const paths of [
    ["crates/meerkat-core/src/lib.rs"],
    ["meta/crates/meerkat-meta/src/lib.rs"],
    ["connect/crates/meerkat-connect/src/lib.rs"],
    ["Cargo.lock", "Makefile"],
  ]) {
    const plan = planFor(paths, ["--event", "push"]);
    const lanes = plan.row_products;
    assert.ok(lanes && typeof lanes === "object", `${paths}: the plan carries row_products`);
    for (const [lane, rows] of Object.entries(lanes)) {
      for (const row of rows) {
        assert.ok(["core", "meta", "connect"].includes(row.product), `${paths}: ${lane} row ${row.name} has product ${row.product}`);
      }
    }
    const sizes = {
      clippy: plan.shards.length,
      main_unit: plan.main_unit_shards.length + plan.main_feature_unit_shards.length,
      integration: plan.integration_suites.filter((row) => !row.paired_with).length + plan.reader_rows.length,
      closure_tests: plan.closure_test_rows.length,
      feature_check: plan.feature_check_jobs.length,
      main_archive_build: plan.main_archive_builds.length,
      main_archive_run: plan.main_archive_runs.length,
    };
    for (const [lane, size] of Object.entries(sizes)) {
      assert.equal(lanes[lane].length, size, `${paths}: row_products.${lane} lists every row`);
    }
    // The CI gate's record joins each job to its row by the job's name, so
    // no two rows of the plan may render the same name (main_unit and
    // main_archive_run share the "Main unit tests (...)" template).
    const rendered = Object.entries(lanes).flatMap(([lane, rows]) => rows.map((row) => LANE_JOBS[lane].name(row)));
    const repeated = rendered.filter((name, index) => rendered.indexOf(name) !== index);
    assert.deepEqual(repeated, [], `${paths}: rows of the plan share a job name`);
  }
  // The gate's record takes row_products for the rows the matrices hold: a
  // planned row that no listed job stands for is recorded from it as one
  // that did not run, and from nothing else, so a row a matrix holds and
  // row_products lacks could fail to run unseen. Lane by lane, row_products
  // therefore names exactly the rows of the matrices that the lane's jobs in
  // ci.yml expand: both waves of a two-wave lane together, the placeholder
  // of an empty matrix left out, by the job name each row renders, on a push
  // and on a pull request. Which output a job expands is read from the job.
  {
    const workflow = readFileSync(resolve(root, ".github/workflows/ci.yml"), "utf8");
    const expandedBy = (job) => {
      const expanded = jobLines(workflow, job)
        .map((line) => /^ {6}matrix: \$\{\{ fromJSON\(needs\.changes\.outputs\.(\w+)\) \}\}$/.exec(line))
        .filter(Boolean);
      assert.equal(expanded.length, 1, `ci.yml's ${job} job expands one matrix of the plan`);
      return expanded[0][1];
    };
    const matrices = Object.fromEntries(Object.entries(LANE_JOBS).map(([lane, { jobs }]) => [lane, jobs.map(expandedBy)]));
    const every = Object.values(matrices).flat();
    assert.equal(new Set(every).size, every.length, "no two jobs of the planned lanes expand one matrix");
    const withRows = new Set();
    for (const paths of [
      ["crates/meerkat-core/src/lib.rs"],
      ["meta/crates/meerkat-meta/src/lib.rs"],
      ["connect/crates/meerkat-connect/src/lib.rs"],
      ["Cargo.lock", "Makefile"],
    ]) {
      for (const event of ["push", "pull_request"]) {
        const github = run(["--format", "github", "--event", event, "--", ...paths]);
        assert.equal(github.status, 0, github.stderr);
        const lines = Object.fromEntries(
          github.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]),
        );
        const lanes = JSON.parse(lines.row_products);
        assert.deepEqual(
          Object.keys(lanes).sort(),
          Object.keys(LANE_JOBS).sort(),
          `${paths} on ${event}: row_products has the lanes of the gate's record, and no other`,
        );
        for (const [lane, outputs] of Object.entries(matrices)) {
          const held = outputs
            .flatMap((output) => JSON.parse(lines[output]).include)
            .filter((row) => row.name !== "none")
            .map((row) => LANE_JOBS[lane].name(row))
            .sort();
          const named = lanes[lane].map((row) => LANE_JOBS[lane].name(row)).sort();
          assert.deepEqual(named, held, `${paths} on ${event}: row_products.${lane} names the rows of ${outputs.join(" and ")}`);
          if (held.length > 0) withRows.add(lane);
        }
      }
    }
    // An empty list beside an empty matrix holds nothing: each lane has rows
    // in one of those plans.
    assert.deepEqual([...withRows].sort(), Object.keys(LANE_JOBS).sort(), "each planned lane has rows in one of the plans compared");
  }
  // A push runs no downstream Clippy row: the products' closure-check rows
  // type-check them against a changed Core, so those are the downstream
  // rows; without a Core change a product's own rows are just its own.
  const core = planFor(["crates/meerkat-core/src/lib.rs"], ["--event", "push"]);
  assert.deepEqual(core.row_products.clippy.filter((row) => row.downstream), [], "a push has no downstream Clippy row");
  assert.deepEqual(
    core.row_products.closure_check.filter((row) => row.downstream).map((row) => row.product).sort(),
    ["connect", "connect", "meta", "meta"],
    "a Core change's downstream type-check rows are the products' closure-check rows, every feature and default features",
  );
  assert.ok(
    core.row_products.closure_check.some((row) => row.product === "core" && !row.downstream),
    "Core's own closure-check row is no downstream row",
  );
  const meta = planFor(["meta/crates/meerkat-meta/src/lib.rs"], ["--event", "push"]);
  // Connect's console and native host depend on meerkat-meta through
  // the meerkat-mobkit alias, even when a different Meta package has
  // the widest build closure. Verify these two edges independently.
  const connectDocs = meta.rustdoc_rows.filter((row) => row.product === "connect");
  for (const consumer of ["meerkat-connect", "toolkit-mobkit"]) {
    assert.ok(meta.closure.includes(consumer), `Meta reaches ${consumer} through the workspace alias`);
    assert.equal(
      connectDocs.filter((row) => row.flags.split(" ").includes(consumer)).length,
      1,
      `a Meta push documents ${consumer} exactly once`,
    );
  }
  assert.deepEqual(meta.row_products.closure_check.filter((row) => row.downstream), [], "without a Core change no row is downstream");
  // A Core change can break a product's test targets, which no pull request
  // row checks when it invalidates meerkat-mob's build: the products'
  // closure-check rows, which Core depends on, then check every target of
  // their part (Core's own part keeps its lib and bin targets), and a
  // product's own change checks lib and bin targets only.
  assert.deepEqual(
    core.closure_check_rows.map((row) => [row.product, row.targets]),
    core.closure_check_rows.map((row) => [row.product, row.product === "core" ? "lib" : "all"]),
    "after a Core change the products' closure-check rows check all targets",
  );
  assert.deepEqual(
    meta.closure_check_rows.map((row) => row.targets),
    meta.closure_check_rows.map(() => "lib"),
    "without a Core change a closure-check row checks lib and bin targets",
  );
  // A Core change can also break code a product compiles only without one of
  // its features: meerkat-meta's default build calls Core's precheck_identity
  // in handle_live_open, which its --all-features build (openai-live) never
  // compiles. Each product's part is then also checked, every target, with
  // its default features, in a downstream row of its own: such a break is a
  // red row Core depends on, even when every --all-features row succeeded.
  {
    const probe = planFor(
      ["crates/meerkat/src/session_runtime/live_orchestration.rs", "crates/meerkat-rpc/src/session_runtime.rs"],
      ["--event", "push"],
    );
    const parts = (features) => probe.closure_check_rows.filter((row) => row.features === features && row.product !== CORE);
    assert.deepEqual(parts("all").map((row) => row.product).sort(), ["connect", "meta"], "the change reaches both products");
    assert.deepEqual(
      parts("default").map((row) => [row.product, row.package_flags, row.targets]),
      parts("all").map((row) => [row.product, row.package_flags, "all"]),
      "after a Core change each product's part is checked with its default features too, every target",
    );
    assert.deepEqual(
      probe.closure_check_rows.filter((row) => row.product === CORE).map((row) => row.features),
      ["all"],
      "Core's own part is checked once, with every feature",
    );
    assert.deepEqual(
      probe.row_products.closure_check.filter((row) => row.downstream).map((row) => row.name).sort(),
      [...parts("all"), ...parts("default")].map((row) => row.name).sort(),
      "the products' default-feature parts are downstream rows",
    );
    // The CI gate's record of a run of this plan in which Meta's default
    // build failed: its default-feature part and Meta's own rows are red,
    // every --all-features row green. Core's acceptance refuses the run for
    // the default-feature part; without that row it would accept it.
    const metaDefault = parts("default").find((row) => row.product === "meta");
    const metaOwn = (lane, row) => row.product === "meta" && !row.downstream && lane !== "rustdoc";
    const record = (defaultConclusion) => {
      const jobs = Object.entries(probe.row_products).flatMap(([lane, rows]) =>
        rows.map((row) => {
          const name = LANE_JOBS[lane].name(row);
          if (lane === "closure_check" && row.name === metaDefault.name) return { name, conclusion: defaultConclusion };
          return { name, conclusion: metaOwn(lane, row) ? "failure" : "success" };
        }),
      );
      const failedLanes = [...(defaultConclusion === "failure" ? ["Closure check"] : []), "Main unit tests", "Closure tests"];
      return recordEvidence({ rowProducts: probe.row_products, jobs, failedLanes, planErrors: 0 });
    };
    const judged = (evidence) =>
      acceptance({ validation_result: "failure", plan: { mode: "workspace" }, product_evidence: evidence }, "core", {
        changedPaths: ["M\tcrates/meerkat/src/session_runtime/live_orchestration.rs", "M\tcrates/meerkat-rpc/src/session_runtime.rs"],
      });
    assert.ok(
      Object.entries(probe.row_products).some(([lane, rows]) => rows.some((row) => metaOwn(lane, row) && lane !== "closure_check")),
      "Meta's own rows test it",
    );
    const refused = judged(record("failure"));
    assert.equal(refused.accepted, false, "Core's acceptance refuses a run whose product default-feature part failed");
    assert.match(refused.reasons.join(" "), new RegExp(`core depends on job Closure check \\(${metaDefault.name}\\)`));
    assert.equal(
      judged(record("success")).accepted,
      true,
      "with that part green, only Meta's own rows failed: rows Core does not depend on",
    );
  }
  // The products' rustdoc rows document their links into Core items, so
  // after a Core change they are downstream rows too.
  assert.deepEqual(
    [...new Set(core.row_products.rustdoc.filter((row) => row.downstream).map((row) => row.product))].sort(),
    ["connect", "meta"],
    "a Core change's product rustdoc rows are downstream rows",
  );
  assert.ok(
    core.row_products.rustdoc.some((row) => row.product === "core" && !row.downstream),
    "Core's own rustdoc rows are no downstream rows",
  );
  assert.deepEqual(meta.row_products.rustdoc.filter((row) => row.downstream), [], "without a Core change no rustdoc row is downstream");
}

// The cost model's line counts. A count is one more than a file's line
// feeds, summed over every `.rs` file under the directory outside `target`,
// `node_modules` and dot entries: what splitting each file's text at "\n"
// gives, which is how the planner counted before it counted bytes. The
// counts are kept by each directory's listing, so an unchanged directory is
// not read again and the kept count is the one a plan uses; a file that
// changes, whatever its size and modification time say, is counted again;
// and a cache that does not parse, or cannot be written, costs a recount and
// nothing else. On this checkout every package's count in a plan is the
// split count of its directory.
if (section()) {
  const splitCount = (dir) => {
    let lines = 0;
    const stack = [dir];
    while (stack.length) {
      const current = stack.pop();
      if (!existsSync(current)) continue;
      for (const entry of readdirSync(current, { withFileTypes: true })) {
        if (entry.name === "target" || entry.name === "node_modules" || entry.name.startsWith(".")) continue;
        const full = join(current, entry.name);
        if (entry.isDirectory()) stack.push(full);
        else if (entry.isFile() && entry.name.endsWith(".rs")) lines += readFileSync(full, "utf8").split("\n").length;
      }
    }
    return lines;
  };
  const scratch = mkdtempSync(join(tmpdir(), "ci-lanes-line-counts-"));
  try {
    const tree = join(scratch, "tree");
    const write = (path, content) => {
      mkdirSync(dirname(join(tree, path)), { recursive: true });
      writeFileSync(join(tree, path), content);
    };
    write("a/src/lib.rs", "fn a() {}\n\nfn b() {}\n");
    write("a/src/empty.rs", "");
    write("a/src/no_final_line_feed.rs", "fn c() {}");
    write("a/src/crlf.rs", "one\r\ntwo\r\n");
    // Bytes that are no UTF-8 around line feeds: a lone 0xff, a lead byte
    // without its continuation, and a three-byte character cut short.
    write("a/src/not_utf8.rs", Buffer.from([0x66, 0x6e, 0xff, 0x0a, 0xc3, 0x0a, 0xe2, 0x82, 0x0a]));
    write("a/src/nested/deep.rs", "x\ny\n");
    write("a/target/skipped.rs", "1\n2\n3\n");
    write("a/node_modules/skipped.rs", "1\n2\n");
    write("a/.hidden/skipped.rs", "1\n");
    write("a/src/.hidden.rs", "1\n");
    write("a/src/notes.txt", "1\n2\n");
    write("b/lib.rs", "only\n");
    // A whole-second modification time, so the rewrite below can restore it
    // exactly.
    const lib = join(tree, "a/src/lib.rs");
    const modified = new Date("2020-01-01T00:00:00Z");
    utimesSync(lib, modified, modified);
    const dirs = [["a", join(tree, "a")], ["b", join(tree, "b")], ["absent", join(tree, "absent")]];
    const expected = [["a", 4 + 1 + 1 + 3 + 4 + 3], ["b", 2], ["absent", 0]];
    assert.deepEqual(dirs.map(([name, dir]) => [name, splitCount(dir)]), expected, "the fixture's split counts");
    const cache = join(scratch, "cache", "counts.json");
    assert.deepEqual([...rustLineCounts(dirs, cache)], expected, "counted bytes give the split counts");
    const stored = statSync(cache).ino;
    assert.deepEqual([...rustLineCounts(dirs, cache)], expected, "and so does the kept count");
    assert.equal(statSync(cache).ino, stored, "an unchanged tree leaves the cache as it is");
    // The kept count is what an unchanged directory gets.
    const kept = JSON.parse(readFileSync(cache, "utf8"));
    assert.deepEqual(Object.keys(kept.directories).sort(), dirs.map(([, dir]) => dir).sort(), "one entry per directory");
    kept.directories[join(tree, "a")].lines = 999;
    writeFileSync(cache, JSON.stringify(kept));
    assert.deepEqual([...rustLineCounts(dirs, cache)], [["a", 999], ["b", 2], ["absent", 0]], "a directory whose listing is unchanged is not read again");
    // A file rewritten with the same size and its old modification time, but
    // another number of lines: its change time differs, so it is counted.
    const before = statSync(lib);
    writeFileSync(lib, "fn a() {} fn b() {}\n\n");
    utimesSync(lib, modified, modified);
    assert.deepEqual([statSync(lib).size, statSync(lib).mtimeMs], [before.size, before.mtimeMs], "the rewritten file has its old size and modification time");
    assert.deepEqual([...rustLineCounts(dirs, cache)], [["a", 15], ["b", 2], ["absent", 0]], "a changed file is counted again");
    // A new file, and a directory that appears.
    write("b/more.rs", "1\n2\n3\n");
    write("absent/lib.rs", "now here\n");
    assert.deepEqual([...rustLineCounts(dirs, cache)], [["a", 15], ["b", 6], ["absent", 2]]);
    assert.deepEqual(dirs.map(([name, dir]) => [name, splitCount(dir)]), [["a", 15], ["b", 6], ["absent", 2]], "the split counts agree after the changes");
    // A cache that does not parse, one of another version, and one that
    // cannot be written.
    writeFileSync(cache, "not json");
    assert.deepEqual([...rustLineCounts(dirs, cache)], [["a", 15], ["b", 6], ["absent", 2]], "a cache that does not parse is counted over");
    assert.equal(JSON.parse(readFileSync(cache, "utf8")).version, 1, "and written anew");
    const other = JSON.parse(readFileSync(cache, "utf8"));
    for (const entry of Object.values(other.directories)) entry.lines = 1;
    writeFileSync(cache, JSON.stringify({ ...other, version: 2 }));
    assert.deepEqual([...rustLineCounts(dirs, cache)], [["a", 15], ["b", 6], ["absent", 2]], "a cache of another version is not read");
    writeFileSync(join(scratch, "file"), "");
    assert.deepEqual([...rustLineCounts(dirs, join(scratch, "file", "counts.json"))], [["a", 15], ["b", 6], ["absent", 2]], "a cache that cannot be written costs only the counting");
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
  const plan = planFor(["docs/reference/build-and-ci.mdx"]);
  const unlike = [...WORKSPACE_BY_NAME.values()]
    .map((pkg) => [pkg.name, plan.package_model[pkg.name]?.lines, splitCount(dirname(pkg.manifest_path))])
    .filter(([, planned, split]) => planned !== split);
  assert.deepEqual(unlike, [], "every package's planned line count is the split count of its directory");
  assert.ok(Object.keys(plan.package_model).length === WORKSPACE_BY_NAME.size && WORKSPACE_BY_NAME.size > 0, "the plan models every workspace package");
}

// Bad arguments fail loudly.
if (section()) {
  const result = run(["--format", "yaml", "--", "crates/meerkat-core/src/lib.rs"]);
  assert.notEqual(result.status, 0, "invalid format is an error");
}

// Checking a machine in its own crate's row must not depend on a different
// selected package happening to enable the shared emitter feature.
if (section()) {
  const push = planFor(["crates/meerkat-machine-dsl-core/src/gen_dispatch.rs"], ["--event", "push"]);
  for (const pkg of ["meerkat-runtime", "meerkat-mob", "meerkat-authorization"]) {
    assert.ok(WORKSPACE_BY_NAME.get(pkg).metadata.meerkat["standalone-tests"].features.includes("transition-exclusivity-checks"), `${pkg}: explicitly requests the check in its own test metadata`);
    const rows = [
      ...push.main_unit_shards.filter((row) => row.packages.includes(pkg)),
      ...push.main_archive_builds.filter((row) => row.package_flags.startsWith(`-p ${pkg} `) && !row.name.includes("[")),
    ];
    assert.ok(rows.length > 0, `${pkg}: own unit rows exist`);
    for (const row of rows) assert.ok(row.package_flags.includes("transition-exclusivity-checks"), `${pkg}: own row enables the check`);
  }
  assert.ok(!FEATURE_UNIT_SUITES.some((suite) => suite.package === "meerkat-machine-kernels" && suite.id === "test-oracle"), "kernels' metadata-enabled lib tests are not duplicated by a feature suite");

  const paths = ["crates/meerkat-machine-dsl-core/src/gen_dispatch.rs"];
  const pr = planFor(paths, ["--event", "pull_request"]);
  const probes = pr.integration_suites.filter((suite) => suite.transition_exclusivity_mode);
  assert.deepEqual(probes.map((suite) => suite.transition_exclusivity_mode).sort(), ["debug-assertions-off", "feature-off"]);
  for (const probe of probes) {
    assert.equal(probe.test_flags, "--test transition_exclusivity");
    assert.equal(probe.package_flags.includes("--features"), probe.transition_exclusivity_mode === "debug-assertions-off", "no-op rows bypass normal metadata feature unification");
  }
  const github = run(["--format", "github", "--event", "pull_request", "--", ...paths]);
  assert.equal(github.status, 0, github.stderr);
  for (const mode of ["feature-off", "debug-assertions-off"]) {
    assert.ok(github.stdout.includes(`"transition_exclusivity_mode":"${mode}"`), `GitHub matrix carries ${mode}`);
  }
  assert.ok(readFileSync(join(here, "../.github/workflows/ci.yml"), "utf8").includes('scripts/check-transition-exclusivity-mode "${TRANSITION_EXCLUSIVITY_MODE}"'), "workflow executes the isolated mode probe");
  const fixture = planFor(["tests/fixtures/machine-dsl-tests/tests/transition_exclusivity.rs"], ["--event", "pull_request"]);
  assert.equal(fixture.integration_suites.filter((suite) => suite.transition_exclusivity_mode).length, 2,
    "the fixture package trigger retains both probes for ordinary source changes; release projections are covered separately");
}

section.done("ci-cargo-lanes fail-closed contracts hold");
