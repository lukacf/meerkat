#!/usr/bin/env node
// The SDK suites' WorkGraph named audiences rows
// (sdks/python/tests/test_workgraph_named_audiences_record_reader.py and
// sdks/typescript/tests/workgraph_named_audiences_record_reader.test.js) read
// a realm through the SDK record readers over a real rkat-rpc and write their
// scene with the workgraph_audience_scene fixture. They take both binaries by
// name only, and where one is not named a row is skipped. A lane that runs
// the suites and does not build both, name both and set the switch that turns
// that skip into a failure passes without running them.
//
// This self-test holds every workflow job that runs both suites to that:
//
// - one step builds rkat-rpc and the fixture in ONE Cargo invocation. Built
//   alone, the fixture resolves the facade's crates with fewer features and
//   compiles them a second time; built together it changes no unit of the
//   rkat-rpc build;
// - the suites step names both binaries from the wrapper's target directory,
//   stops when the wrapper names none or a binary is missing, and sets the
//   switch;
// - the names are the rows' own. MEERKAT_BIN_PATH and MEERKAT_RPC_BINARY are
//   read by the client under test wherever a row gives it no binary: named
//   for a whole suite they made 30 Python rows and 21 TypeScript rows start
//   the real rkat-rpc where they start a stand-in, and fail. Neither the
//   job nor the workflow above its jobs sets either;
// - the job and the two steps run on the lane's own conditions, written
//   below, and the job does not continue on an error: two steps that agree
//   on a condition that never holds would run nothing.
//
// The suites' skill resources rows
// (sdks/python/tests/test_skill_resources_session.py and
// sdks/typescript/tests/skill_resources_session.test.js) drive the same
// rkat-rpc with a scripted model and need no fixture. They take the binary
// by a name of their own and are skipped where it is not named, so the same
// suites step names it to them and sets their switch. The near-compaction
// switch's rows (sdks/python/tests/test_compaction_near_notice_session.py
// and sdks/typescript/tests/compaction_near_notice_session.test.js) are
// rows of the same kind and take the binary by the same name, under the
// same switch. So do the placed work orders rows
// (sdks/python/tests/test_placed_work_orders.py and
// sdks/typescript/tests/placed_work_orders.test.js), which call no model.
//
// Every job of every workflow that runs an SDK suite is either one of those
// or named below as a job that runs the suites without the rows, with its
// reason: a new copy of the suites cannot skip the rows unseen. A job runs
// a suite when a step runs the Make targets (test-sdk-python,
// test-sdk-typescript, test-sdk-suites) or runs pytest or `npm test` in an
// SDK directory; no composite action may run one. A suite started some
// other way (through a script a step calls) is outside this search: the
// scripts that run the Make targets today are named below, and a new one
// fails. Each mutation of the real workflow text must be reported.
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const workflowsDir = resolve(root, ".github/workflows");

const RPC = "MEERKAT_WORKGRAPH_AUDIENCE_RPC";
// The client's own binary variables: never set for a whole suite.
const CLIENT_BINARY_NAMES = ["MEERKAT_BIN_PATH", "MEERKAT_RPC_BINARY"];
const SCENE = "MEERKAT_WORKGRAPH_AUDIENCE_SCENE";
const REQUIRE = "MEERKAT_REQUIRE_WORKGRAPH_AUDIENCE_ROWS";
const FIXTURE_BIN = "workgraph_audience_scene";
const ROW_FILES = [
  "sdks/python/tests/test_workgraph_named_audiences_record_reader.py",
  "sdks/typescript/tests/workgraph_named_audiences_record_reader.test.js",
];
// The skill resources rows: the same rkat-rpc under their own name, and
// their own switch. The near-compaction switch's rows and the placed work
// orders rows read both names too.
const SKILL_RPC = "MEERKAT_SKILL_RESOURCES_RPC";
const SKILL_REQUIRE = "MEERKAT_REQUIRE_SKILL_RESOURCES_ROWS";
const SKILL_ROW_FILES = [
  "sdks/python/tests/test_skill_resources_session.py",
  "sdks/typescript/tests/skill_resources_session.test.js",
  "sdks/python/tests/test_compaction_near_notice_session.py",
  "sdks/typescript/tests/compaction_near_notice_session.test.js",
  "sdks/python/tests/test_placed_work_orders.py",
  "sdks/typescript/tests/placed_work_orders.test.js",
];
// Every switch that turns a skipped row into a failure.
const SWITCHES = [REQUIRE, SKILL_REQUIRE];

// The build step's body and the suites step's body, apart from a condition.
const BUILD_STEP = [
  `        run: ./scripts/repo-cargo build -p meerkat-rpc --bin rkat-rpc -p surface-build-fixtures --bin ${FIXTURE_BIN}`,
];
const REQUIRE_LINE = `          ${REQUIRE}: "1"`;
const SKILL_REQUIRE_LINE = `          ${SKILL_REQUIRE}: "1"`;
const TARGET_CHECK_LINE = `          [[ -n "\${target_dir}" ]] || { echo "::error::the Cargo wrapper printed no target directory for the SDK suites' binaries"; exit 1; }`;
const RPC_LINE = `          export ${RPC}="\${target_dir}/debug/rkat-rpc"`;
const SCENE_LINE = `          export ${SCENE}="\${target_dir}/debug/${FIXTURE_BIN}"`;
const SKILL_RPC_LINE = `          export ${SKILL_RPC}="\${${RPC}}"`;
const BINARY_CHECK_LINES = [
  `          for binary in "\${${RPC}}" "\${${SCENE}}"; do`,
  `            [[ -x "\${binary}" ]] || { echo "::error::the SDK suites' WorkGraph named audiences rows need \${binary}, which the build step did not leave"; exit 1; }`,
  "          done",
];
const SUITES_STEP = [
  "        env:",
  REQUIRE_LINE,
  SKILL_REQUIRE_LINE,
  "        run: |",
  `          target_dir="$(./scripts/repo-cargo --print-env | sed -n 's/^CARGO_TARGET_DIR=//p')"`,
  TARGET_CHECK_LINE,
  RPC_LINE,
  SCENE_LINE,
  SKILL_RPC_LINE,
  ...BINARY_CHECK_LINES,
  "          make -j2 test-sdk-python test-sdk-typescript",
];

// The jobs that run both suites with the rows, each with the conditions it
// runs on: the job's own `if` line and the two steps' (none where a step
// runs whenever its job does). A changed condition is changed here, with
// the reason the rows still run under it.
const PUSH_ONLY = "        if: ${{ github.event_name == 'push' }}";
const LANES_WITH_THE_ROWS = [
  {
    file: "ci.yml",
    job: "sdk-host",
    jobCondition:
      "    if: ${{ !cancelled() && needs.changes.result == 'success' && needs.stagger.result == (github.event_name == 'pull_request' && 'skipped' || 'success') && ((github.event_name == 'push' && (needs.changes.outputs.core_changed == 'true' || needs.changes.outputs.sdk_host == 'true' || needs.changes.outputs.examples_browser == 'true')) || (github.event_name != 'push' && needs.changes.outputs.examples_browser == 'true')) }}",
    // A pull request runs this job for the example suites only; the build
    // and the SDK suites are the push's.
    stepCondition: [PUSH_ONLY],
  },
  { file: "nightly.yml", job: "sdk-host", jobCondition: "    if: ${{ !cancelled() && !inputs.graph_only }}", stepCondition: [] },
  { file: "cargo.yml", job: "sdk-host", jobCondition: "    if: ${{ needs.changes.outputs.sdk_changed == 'true' }}", stepCondition: [] },
];
// The jobs that run an SDK suite without the rows: there the rows are
// skipped, and their skip reason says that they did not run.
const LANES_WITHOUT_THE_ROWS = new Map([
  [
    "release.yml release_validate_cargo",
    "a release's fallback repeat of the suites; it builds rkat-rpc alone and names no binary",
  ],
  [
    "sdk-installer-rows.yml installer",
    "the installer test files by name on Windows and macOS, never a whole suite; it builds no binary, and those files hold none of the rows",
  ],
]);
// The scripts that run the suites' Make targets outside a workflow job's own
// steps. Neither names a binary, so the rows are skipped there.
const SCRIPTS_WITHOUT_THE_ROWS = new Map([
  ["scripts/buildbuddy-ci-full", "the BuildBuddy full lane's host leg: builds rkat-rpc alone"],
  ["scripts/affected-tests.mjs", "the local plan of the tests a change affects: it builds no fixture"],
]);

const isComment = (line) => line.trim().startsWith("#");

// A workflow's lines above its jobs and its jobs, read without a YAML
// package: a job starts at a key indented two spaces under `jobs:`, and
// comment and blank lines are left out.
function partsOf(workflow) {
  const lines = workflow.split("\n");
  const start = lines.indexOf("jobs:");
  assert.ok(start >= 0, "a workflow has a jobs key");
  const above = lines.slice(0, start).filter((line) => line.trim() !== "" && !isComment(line));
  const jobs = new Map();
  let current = null;
  for (const line of lines.slice(start + 1)) {
    if (/^\S/.test(line)) break;
    const key = /^ {2}([A-Za-z0-9_-]+):\s*$/.exec(line);
    if (key) {
      current = [];
      jobs.set(key[1], current);
      continue;
    }
    if (current === null || line.trim() === "" || isComment(line)) continue;
    current.push(line);
  }
  return { above, jobs };
}
const jobsOf = (workflow) => partsOf(workflow).jobs;

// A job's steps: each starts at `      - `, and its first line is its name.
function stepsOf(jobLines) {
  const steps = [];
  for (const line of jobLines) {
    if (/^ {6}- /.test(line)) steps.push({ head: line, body: [] });
    else if (steps.length > 0 && /^ {8}/.test(line)) steps[steps.length - 1].body.push(line);
  }
  return steps;
}

const SUITE_TARGET = /\btest-sdk-(python|typescript|suites)\b/;
const SDK_DIRECTORY = /\bsdks\/(python|typescript)\b/;
// `npm test` in any spelling that runs the package's test script: `npm test`,
// `npm run test`, and either with options before it (`npm --prefix DIR test`).
// A named script such as `test:live-smoke` is not the suite.
const SUITE_RUNNER = /\bpytest\b|\bnpm(\s+\S+)*?\s+(run\s+)?test(\s|$)/;
// A step runs an SDK suite when it runs one of the Make targets, or runs
// pytest or `npm test` and names an SDK directory (its working directory, a
// `cd`, a `--prefix` or a path).
function stepRunsAnSdkSuite(step) {
  const lines = [step.head, ...step.body];
  if (lines.some((line) => SUITE_TARGET.test(line))) return true;
  return lines.some((line) => SDK_DIRECTORY.test(line)) && lines.some((line) => SUITE_RUNNER.test(line));
}
const runsBothSuites = (step) =>
  step.body.some((line) => /\bmake\b/.test(line) && line.includes("test-sdk-python") && line.includes("test-sdk-typescript"));
const buildsWithCargo = (line) => line.includes("repo-cargo build");
const condition = (step) => step.body.filter((line) => /^ {8}if: /.test(line));
const withoutCondition = (step) => step.body.filter((line) => !/^ {8}if: /.test(line));
const same = (actual, expected) => {
  try {
    assert.deepEqual(actual, expected);
    return true;
  } catch {
    return false;
  }
};

// What is wrong with a job that must run the suites with the rows; empty
// when nothing is.
function laneFaults(workflow, { job, jobCondition, stepCondition }) {
  const { above, jobs } = partsOf(workflow);
  const jobLines = jobs.get(job);
  if (!jobLines) return [`no ${job} job`];
  const steps = stepsOf(jobLines);
  const faults = [];
  const suites = steps.filter(runsBothSuites);
  if (suites.length !== 1) return [`${suites.length} steps run both SDK suites, not one`];
  const suitesAt = steps.indexOf(suites[0]);
  const builds = steps.filter((step) => step.body.some(buildsWithCargo));
  const fixtureBuilds = builds.filter((step) => step.body.some((line) => buildsWithCargo(line) && line.includes("surface-build-fixtures")));
  const rpcBuilds = builds.filter((step) => step.body.some((line) => buildsWithCargo(line) && line.includes("-p meerkat-rpc")));
  if (fixtureBuilds.length === 0) faults.push(`no step builds the ${FIXTURE_BIN} fixture`);
  if (rpcBuilds.length !== 1) faults.push(`${rpcBuilds.length} steps build rkat-rpc, not one`);
  const build = rpcBuilds[0];
  if (build) {
    if (steps.indexOf(build) > suitesAt) faults.push("the build step comes after the suites");
    if (!same(withoutCondition(build), BUILD_STEP)) {
      faults.push("the build step is not the one invocation that builds rkat-rpc and the fixture together");
    }
    if (fixtureBuilds.some((step) => step !== build)) faults.push("the fixture is built by an invocation of its own");
    if (!same(condition(build), stepCondition)) faults.push("the build step does not run on the lane's condition");
  }
  if (!same(condition(suites[0]), stepCondition)) faults.push("the suites step does not run on the lane's condition");
  if (!same(withoutCondition(suites[0]), SUITES_STEP)) {
    faults.push("the suites step does not name every binary, stop on a missing one and set the switches that fail a skipped row");
  }
  // The job's own keys: the lines above its steps.
  const steplessAt = jobLines.indexOf("    steps:");
  const jobKeys = jobLines.slice(0, steplessAt === -1 ? 0 : steplessAt);
  if (!same(jobKeys.filter((line) => /^ {4}if: /.test(line)), [jobCondition])) faults.push("the job does not run on the lane's condition");
  if (jobKeys.some((line) => /^ {4}continue-on-error:/.test(line))) faults.push("the job continues on an error");
  for (const name of CLIENT_BINARY_NAMES) {
    if (jobLines.some((line) => line.includes(name))) {
      faults.push(`the job sets ${name}, which the client under test reads in every row that gives it no binary`);
    }
    if (above.some((line) => line.includes(name))) {
      faults.push(`the workflow sets ${name} above its jobs, which the client under test reads in every row that gives it no binary`);
    }
  }
  return faults;
}

// The jobs of a workflow that run an SDK suite.
const suiteJobsOf = (workflow) =>
  [...jobsOf(workflow)].filter(([, lines]) => stepsOf(lines).some(stepRunsAnSdkSuite)).map(([job]) => job);

const read = (name) => readFileSync(resolve(workflowsDir, name), "utf8");

// The rows read exactly the names the lanes set, never the client's own,
// and the fixture is a binary of the fixtures crate.
for (const file of ROW_FILES) {
  const text = readFileSync(resolve(root, file), "utf8");
  for (const name of [RPC, SCENE, REQUIRE]) {
    assert.ok(text.includes(name), `${file} reads ${name}`);
  }
  for (const name of CLIENT_BINARY_NAMES) {
    assert.ok(!text.includes(`"${name}"`), `${file} takes no binary from ${name}`);
  }
}
// The skill resources rows and the near-compaction switch's rows read these
// two names, never the client's own and never the audiences rows'.
for (const file of SKILL_ROW_FILES) {
  const text = readFileSync(resolve(root, file), "utf8");
  for (const name of [SKILL_RPC, SKILL_REQUIRE]) {
    assert.ok(text.includes(name), `${file} reads ${name}`);
  }
  for (const name of [...CLIENT_BINARY_NAMES, RPC, SCENE, REQUIRE]) {
    assert.ok(!text.includes(`"${name}"`), `${file} takes nothing from ${name}`);
  }
}
// The fixture is a binary of the fixtures crate by its place: Cargo takes a
// file under src/bin as a binary of that name. The crate's manifest names no
// entry for it (the module lock records the manifest's bytes).
assert.ok(
  existsSync(resolve(root, `tests/fixtures/surface-build-fixtures/src/bin/${FIXTURE_BIN}.rs`)),
  `surface-build-fixtures has a ${FIXTURE_BIN} binary`,
);
assert.doesNotMatch(
  readFileSync(resolve(root, "tests/fixtures/surface-build-fixtures/Cargo.toml"), "utf8"),
  /^autobins\s*=\s*false/m,
  "surface-build-fixtures takes the files under src/bin as binaries",
);

// Every lane that runs both suites builds and names both binaries and sets
// the switch, on its own conditions.
for (const lane of LANES_WITH_THE_ROWS) {
  assert.deepEqual(laneFaults(read(lane.file), lane), [], `${lane.file} ${lane.job} runs the SDK suites with the named audiences rows`);
}

// No other job of any workflow runs an SDK suite, apart from the ones named
// as running them without the rows; both lists name jobs that do; and no
// composite action runs one.
{
  const listed = new Set([...LANES_WITH_THE_ROWS.map(({ file, job }) => `${file} ${job}`), ...LANES_WITHOUT_THE_ROWS.keys()]);
  const found = new Set();
  for (const file of readdirSync(workflowsDir).filter((name) => /\.ya?ml$/.test(name)).sort()) {
    for (const job of suiteJobsOf(read(file))) found.add(`${file} ${job}`);
  }
  for (const lane of found) {
    assert.ok(
      listed.has(lane),
      `${lane} runs an SDK suite: it must build and name the rows' binaries and set ${SWITCHES.join(" and ")}, or be named as a lane without the rows`,
    );
  }
  for (const lane of listed) {
    assert.ok(found.has(lane), `${lane} is listed and runs no SDK suite`);
  }
  for (const [lane, reason] of LANES_WITHOUT_THE_ROWS) {
    assert.ok(reason.length > 0, `${lane} has a reason`);
    const [file, job] = lane.split(" ");
    for (const name of SWITCHES) {
      assert.ok(
        !jobsOf(read(file)).get(job).some((line) => line.includes(name)),
        `${lane} sets ${name}: it belongs with the lanes that run the rows`,
      );
    }
  }
  const actionsDir = resolve(root, ".github/actions");
  for (const action of readdirSync(actionsDir).sort()) {
    for (const name of ["action.yml", "action.yaml"]) {
      let text;
      try {
        text = readFileSync(resolve(actionsDir, action, name), "utf8");
      } catch {
        continue;
      }
      const lines = text.split("\n").filter((line) => !isComment(line));
      assert.ok(
        !lines.some((line) => SUITE_TARGET.test(line)) && !(lines.some((line) => SDK_DIRECTORY.test(line)) && lines.some((line) => SUITE_RUNNER.test(line))),
        `.github/actions/${action} runs an SDK suite: a job that uses it would not be found here`,
      );
    }
  }
}

// The scripts that run the suites' Make targets are the named ones (this
// file and the other self-tests aside), and none sets the switch.
{
  const scriptsDir = resolve(root, "scripts");
  const found = new Set();
  for (const name of readdirSync(scriptsDir).sort()) {
    const path = resolve(scriptsDir, name);
    if (!statSync(path).isFile() || /selftest/.test(name)) continue;
    if (SUITE_TARGET.test(readFileSync(path, "utf8"))) found.add(`scripts/${name}`);
  }
  assert.deepEqual([...found].sort(), [...SCRIPTS_WITHOUT_THE_ROWS.keys()].sort(), "the scripts that run the SDK suites' Make targets are the named ones");
  for (const [script, reason] of SCRIPTS_WITHOUT_THE_ROWS) {
    assert.ok(reason.length > 0, `${script} has a reason`);
    for (const name of SWITCHES) {
      assert.ok(!readFileSync(resolve(root, script), "utf8").includes(name), `${script} sets ${name}: it must then build and name the rows' binaries`);
    }
  }
}

// Mutations of the real ci.yml text: each is a way the lane could stop
// running the rows and stay green, and each must be reported.
{
  const workflow = read("ci.yml");
  const lane = LANES_WITH_THE_ROWS[0];
  const buildLine = BUILD_STEP[0];
  const suitesHead = `${PUSH_ONLY}\n${SUITES_STEP[0]}\n${REQUIRE_LINE}\n`;
  const never = "        if: ${{ false }}";
  const mutations = [
    ["the fixture is not built", (text) => text.replace(buildLine, "        run: ./scripts/repo-cargo build -p meerkat-rpc")],
    [
      "the fixture is built by an invocation of its own",
      (text) =>
        text.replace(
          buildLine,
          `        run: |\n          ./scripts/repo-cargo build -p meerkat-rpc\n          ./scripts/repo-cargo build -p surface-build-fixtures --bin ${FIXTURE_BIN}`,
        ),
    ],
    ["the switch is not set", (text) => text.replace(`${REQUIRE_LINE}\n`, "")],
    ["the switch is off", (text) => text.replace(REQUIRE_LINE, `          ${REQUIRE}: "0"`)],
    ["the skill resources rows' switch is not set", (text) => text.replace(`${SKILL_REQUIRE_LINE}\n`, "")],
    ["the skill resources rows' switch is off", (text) => text.replace(SKILL_REQUIRE_LINE, `          ${SKILL_REQUIRE}: "0"`)],
    ["neither switch is set", (text) => text.replace(`${SUITES_STEP[0]}\n${REQUIRE_LINE}\n${SKILL_REQUIRE_LINE}\n`, "")],
    ["the fixture is not named", (text) => text.replace(`${SCENE_LINE}\n`, "")],
    ["rkat-rpc is not named", (text) => text.replace(`${RPC_LINE}\n`, "")],
    ["rkat-rpc is not named to the skill resources rows", (text) => text.replace(`${SKILL_RPC_LINE}\n`, "")],
    ["a missing binary does not stop the step", (text) => text.replace(`${BINARY_CHECK_LINES.join("\n")}\n`, "")],
    ["a wrapper that names no target directory does not stop the step", (text) => text.replace(`${TARGET_CHECK_LINE}\n`, "")],
    [
      "the client's own binary variable is set for the whole suites",
      (text) => text.replace(`${REQUIRE_LINE}\n`, `${REQUIRE_LINE}\n          MEERKAT_BIN_PATH: /usr/local/bin/rkat-rpc\n`),
    ],
    [
      "the client's own binary variable is set above the jobs",
      (text) => text.replace("\njobs:\n", "\nenv:\n  MEERKAT_BIN_PATH: /usr/local/bin/rkat-rpc\n\njobs:\n"),
    ],
    [
      "the suites run where the build did not",
      (text) => text.replace(`${PUSH_ONLY}\n${buildLine}`, `        if: \${{ github.event_name == 'workflow_dispatch' }}\n${buildLine}`),
    ],
    [
      "both steps run on a condition that never holds",
      (text) => text.replace(`${PUSH_ONLY}\n${buildLine}`, `${never}\n${buildLine}`).replace(suitesHead, `${never}\n${SUITES_STEP[0]}\n${REQUIRE_LINE}\n`),
    ],
    ["the job runs on a condition that never holds", (text) => text.replace(lane.jobCondition, "    if: ${{ false }}")],
    ["the job continues on an error", (text) => text.replace(lane.jobCondition, `${lane.jobCondition}\n    continue-on-error: true`)],
  ];
  for (const [label, mutate] of mutations) {
    const mutated = mutate(workflow);
    assert.notEqual(mutated, workflow, `mutation "${label}" changes ci.yml`);
    assert.notDeepEqual(laneFaults(mutated, lane), [], `mutation "${label}" is reported`);
  }
  // A new job that runs a suite, each way the search knows, is found (and,
  // being in neither list, fails the check above).
  const newJobs = [
    ["through the suites' common Make target", "        run: make test-sdk-suites"],
    ["with pytest in the Python SDK directory", "        working-directory: sdks/python\n        run: python -m pytest -q tests"],
    ["with npm test in the TypeScript SDK directory", "        run: |\n          cd sdks/typescript\n          npm test"],
    ["with npm test given the TypeScript SDK directory as its prefix", "        run: npm --prefix sdks/typescript test"],
  ];
  // What is not a suite run: the SDK's build, and a named script of its own.
  for (const [label, body] of [
    ["builds the TypeScript SDK", "        run: |\n          npm --prefix sdks/typescript install --ignore-scripts\n          npm --prefix sdks/typescript run build"],
    ["runs the TypeScript SDK's live smoke script", "        working-directory: sdks/typescript\n        run: npm run test:live-smoke"],
  ]) {
    const added = `${workflow.replace(/\n*$/, "\n")}\n  not-a-suites-job:\n    runs-on: ubuntu-24.04\n    steps:\n      - name: Other\n${body}\n`;
    assert.ok(!suiteJobsOf(added).includes("not-a-suites-job"), `a job that ${label} is not taken for a suite run`);
  }
  for (const [label, body] of newJobs) {
    const added = `${workflow.replace(/\n*$/, "\n")}\n  another-suites-job:\n    runs-on: ubuntu-24.04\n    steps:\n      - name: Suites\n${body}\n`;
    assert.ok(suiteJobsOf(added).includes("another-suites-job"), `a new job that runs a suite ${label} is found`);
  }
  assert.deepEqual(suiteJobsOf(workflow), [lane.job], "ci.yml's one job that runs an SDK suite is the lane's");
  console.log(
    `ci-sdk-workgraph-audience-rows-selftest: OK (${LANES_WITH_THE_ROWS.length} lanes run the rows, ${LANES_WITHOUT_THE_ROWS.size} job and ${SCRIPTS_WITHOUT_THE_ROWS.size} scripts named without them, ${mutations.length} mutations reported, ${newJobs.length} new jobs found)`,
  );
}
