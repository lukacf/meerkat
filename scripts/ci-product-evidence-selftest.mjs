#!/usr/bin/env node
// Self-test for scripts/ci-product-evidence.mjs: the product rule each
// release gate applies to a failed exact-main CI run, the record the CI gate
// writes, the artifact reader, and the tables that join ci.yml's jobs and
// the gate's lane names to products, checked against ci.yml itself. No
// network.

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { dirname, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { deflateRawSync } from "node:zlib";

import { ARCHIVED_UNIT_LANES } from "./ci-cargo-lanes.mjs";
import {
  EVIDENCE_INPUTS,
  EVIDENCE_VERSION,
  GATE_JOB,
  GATE_LANES,
  LANE_JOBS,
  PUBLISHED_FLOOR,
  SINGLE_JOBS,
  TLC_AUDITS,
  acceptance,
  attestationOfRun,
  listAttemptJobs,
  readZipEntry,
  recordEvidence,
} from "./ci-product-evidence.mjs";
import { loadProducts, productOfPath } from "./ci-products.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const workflow = readFileSync(resolve(here, "../.github/workflows/ci.yml"), "utf8");

// --- The tables against ci.yml -------------------------------------------

// Each top-level job: its key, its `name:` and its whole block.
const jobs = new Map();
{
  const lines = workflow.split("\n");
  const start = lines.indexOf("jobs:");
  let key = null;
  let block = [];
  for (const line of lines.slice(start + 1)) {
    const header = /^  ([A-Za-z0-9_-]+):\s*$/.exec(line);
    if (header) {
      if (key) jobs.set(key, block.join("\n"));
      key = header[1];
      block = [];
    } else if (key) {
      block.push(line);
    }
  }
  if (key) jobs.set(key, block.join("\n"));
}
const nameOf = (key) => /^ {4}name: (.+)$/m.exec(jobs.get(key) ?? "")?.[1];

// Each planned lane: the jobs that run its rows render the template's name
// and read the planner's matrix of that lane.
const LANE_MATRICES = {
  clippy: ["shard_matrix", "shard_rest_matrix"],
  unit: ["unit_shard_matrix"],
  main_unit: ["main_unit_shard_matrix", "main_unit_rest_shard_matrix"],
  main_archive_build: ["main_archive_build_matrix"],
  main_archive_run: ["main_archive_run_matrix"],
  integration: ["integration_matrix"],
  closure_tests: ["closure_test_matrix", "closure_test_rest_matrix"],
  feature_check: ["feature_check_matrix", "feature_check_rest_matrix"],
  closure_check: ["closure_check_matrix"],
  rustdoc: ["rustdoc_matrix"],
};
const placeholderRow = { name: "${{ matrix.name }}", features: "${{ matrix.features }}" };
const covered = new Set([ "gate" ]);
assert.deepEqual(Object.keys(LANE_JOBS).sort(), Object.keys(LANE_MATRICES).sort(), "every planned lane has its matrices");
for (const [lane, spec] of Object.entries(LANE_JOBS)) {
  spec.jobs.forEach((key, index) => {
    assert.ok(jobs.has(key), `ci.yml has the ${key} job of lane ${lane}`);
    assert.equal(nameOf(key), spec.name(placeholderRow), `ci.yml's ${key} job renders lane ${lane}'s name`);
    const matrix = LANE_MATRICES[lane][Math.min(index, LANE_MATRICES[lane].length - 1)];
    assert.ok(jobs.get(key).includes(`needs.changes.outputs.${matrix}`), `ci.yml's ${key} job reads ${matrix}`);
    covered.add(key);
  });
}
assert.equal(GATE_JOB, nameOf("gate"), "the gate job's name");
// Every other job is a single job of known product, a TLC audit part or a
// published-floor row: a new job needs a product before it can count.
for (const [key] of jobs) {
  if (covered.has(key)) continue;
  const name = nameOf(key);
  const known =
    Object.hasOwn(SINGLE_JOBS, name) ||
    TLC_AUDITS.test(name.replace("${{ matrix.part }}", "audits-a")) ||
    PUBLISHED_FLOOR.test(name.replace("${{ matrix.product }}", "meta"));
  assert.ok(known, `ci.yml job ${key} (${name}) has no product in scripts/ci-product-evidence.mjs`);
}
for (const name of Object.keys(SINGLE_JOBS)) {
  assert.ok([...jobs.keys()].some((key) => nameOf(key) === name), `SINGLE_JOBS names ${name}, which is no ci.yml job`);
}
// Each single job's product, pinned: moving a job to another product changes
// which releases its failure can block, so it changes this list too.
assert.deepEqual(
  SINGLE_JOBS,
  {
    "Change classification": "core",
    "Stagger the short rows": "core",
    "Format + governance": "core",
    "CI lane classifier selftest": "core",
    "Path classifier selftest": "core",
    "Generation ratchets": "core",
    "Typed governance gates": "core",
    "Typed governance gates (machine-authority docs)": "core",
    "Governed JSONL": "core",
    "MCP confinement positive (Linux)": "core",
    "wasm32 check": "core",
    "Python + TypeScript SDK suites": "core",
    "Example web suites": "core",
    "WASM timer ownership": "core",
    "Bazel graph check": "core",
    "Connect packaging, host adapters, SDK, Console panel and docs": "connect",
  },
  "every single job's product",
);
{
  const evidence = recordEvidence({
    rowProducts: {},
    jobs: [
      { name: "Bounded TLC audits (audits-a)", conclusion: "success" },
      { name: "Published floor (core)", conclusion: "success" },
      { name: "Published floor (meta)", conclusion: "success" },
      { name: "Published floor (connect)", conclusion: "success" },
    ],
    failedLanes: [],
    planErrors: 0,
  });
  assert.deepEqual(
    evidence.jobs.map((entry) => [entry.name, entry.product]),
    [
      ["Bounded TLC audits (audits-a)", "core"],
      ["Published floor (core)", "core"],
      ["Published floor (meta)", "meta"],
      ["Published floor (connect)", "connect"],
    ],
    "a TLC audit part is Core's and a published-floor row its product's",
  );
}
// Every lane the gate's lane check names judges jobs that exist.
const gateBlock = jobs.get("gate");
const checked = new Set(
  [...gateBlock.matchAll(/(?:require_success|require_ran|forbid_failure) "([^"$][^"]*)"/g)].map((match) => match[1]),
);
for (const match of gateBlock.matchAll(/for lane in ((?:"?[A-Za-z0-9 +()-]+"?:"\$\{[A-Z_]+\}" ?)+); do/g)) {
  for (const entry of match[1].matchAll(/"?([A-Za-z0-9 +()-]+?)"?:"\$\{/g)) checked.add(entry[1].trim());
}
assert.ok(checked.size >= 20, `the lane check names its lanes (${checked.size} found)`);
for (const lane of checked) {
  assert.ok(Object.hasOwn(GATE_LANES, lane), `the gate's lane ${lane} is not in GATE_LANES`);
}
const jobNames = [...jobs.keys()].map(nameOf);
for (const [lane, spec] of Object.entries(GATE_LANES)) {
  for (const exact of spec.exact ?? []) assert.ok(jobNames.includes(exact), `GATE_LANES ${lane}: no job is named ${exact}`);
  for (const prefix of spec.prefix ?? []) {
    assert.ok(jobNames.some((name) => name.startsWith(prefix)), `GATE_LANES ${lane}: no job name starts with ${prefix}`);
  }
}
// The lane check records what the evidence reads.
for (const needle of ["flagged_lanes+=(", "plan_errors=$((plan_errors + 1))", "failed_lanes=", "plan_errors="]) {
  assert.ok(gateBlock.includes(needle), `the gate's lane check records ${needle}`);
}
// The attestation is green only when every gate step that can fail the gate
// before it succeeded, the budget step included.
assert.ok(gateBlock.includes("        id: budget\n"), "the budget step has an id the attestation reads");
assert.ok(gateBlock.includes("          BUDGET_OUTCOME: ${{ steps.budget.outcome }}"), "the attestation reads the budget step");
assert.match(
  gateBlock,
  /if \[\[ "\$\{LANES_OUTCOME\}" == "success" && .*"\$\{BUDGET_OUTCOME\}" == "success" \]\]; then\n\s+validation_result=success/,
  "validation_result is success only when the lane check and the budget step succeeded",
);
// The record lists the attempt's jobs 30 a page, retrying a server error as
// the budget step does, and knows the plan's count for each lane wave: every
// count it reads is the one that lane job's `if:` reads.
assert.ok(gateBlock.includes("          API_RETRY_DELAYS: 5 10 20\n"), "the record retries a server error");
const waveCounts = /          WAVE_COUNTS: >-\n((?:            .*\n)+)/.exec(gateBlock);
assert.ok(waveCounts, "the record step names the plan's wave counts");
const counted = [...waveCounts[1].matchAll(/"([a-z-]+)": "\$\{\{ needs\.changes\.outputs\.([a-z_]+) \}\}"/g)];
const countedJobs = Object.values(LANE_JOBS).flatMap((spec) => spec.jobs).filter((key) => !["closure-check", "rustdoc"].includes(key));
assert.deepEqual(counted.map((match) => match[1]).sort(), [...countedJobs].sort(), "a count for every lane job that shares a lane's name");
for (const [, key, output] of counted) {
  assert.match(jobs.get(key) ?? "", new RegExp(`^    if: .*needs\\.changes\\.outputs\\.${output} != '0'`, "m"), `${key} runs on ${output}`);
}
JSON.parse(waveCounts[1].replace(/\$\{\{[^}]*\}\}/g, "0").replaceAll("\n", " "));

// --- The rule --------------------------------------------------------------

const job = (name, conclusion, product, downstream = false) => ({ name, conclusion, product, downstream });
const GREEN = [
  job("Change classification", "success", "core"),
  job("Format + governance", "success", "core"),
  job("Clippy (core)", "success", "core"),
  job("Clippy (downstream meta)", "success", "meta", true),
  job("Clippy (meta)", "success", "meta"),
  job("Main unit tests (core)", "success", "core"),
  job("Main unit tests (meta)", "success", "meta"),
  job("Main unit tests (connect[console])", "success", "connect"),
  job("Connect packaging, host adapters, SDK, Console panel and docs", "success", "connect"),
  job("Unit tests (none)", "skipped", null),
];
function attestation({ jobs: list = GREEN, failedLanes = [], planErrors = 0, result = "failure", mode = "workspace", version = EVIDENCE_VERSION } = {}) {
  return {
    schema_version: 4,
    validation_result: result,
    plan: { mode },
    product_evidence: { version, plan_errors: planErrors, failed_lanes: failedLanes, jobs: list },
  };
}
const fail = (name, conclusion = "failure") => GREEN.map((entry) => (entry.name === name ? { ...entry, conclusion } : entry));
// The judged commit changed none of the evidence's inputs (see below): its
// changes as `git diff --name-status --no-renames` lists them.
const verdict = (record, product) => acceptance(record, product, { changedPaths: ["M\tcrates/meerkat-core/src/lib.rs"] });
const expectRule = (label, record, expected) => {
  for (const [product, accepted] of Object.entries(expected)) {
    const { accepted: actual, reasons } = verdict(record, product);
    assert.equal(actual, accepted, `${label}: ${product} ${accepted ? "accepts" : "refuses"} (${reasons.join("; ")})`);
  }
};

expectRule(
  "a failed run whose attestation says every lane succeeded",
  { schema_version: 4, validation_result: "success" },
  { core: false, meta: false, connect: false },
);
expectRule(
  "a Connect row red (0.9.11)",
  attestation({ jobs: fail("Main unit tests (connect[console])"), failedLanes: ["Main unit tests"] }),
  { core: true, meta: true, connect: false },
);
expectRule(
  "Connect's checks red",
  attestation({
    jobs: fail("Connect packaging, host adapters, SDK, Console panel and docs"),
    failedLanes: ["Connect packaging, Console panel and docs"],
  }),
  { core: true, meta: true, connect: false },
);
expectRule(
  "a Meta row red",
  attestation({ jobs: fail("Main unit tests (meta)"), failedLanes: ["Main unit tests"] }),
  { core: true, meta: false, connect: false },
);
expectRule(
  "a downstream type-check row red",
  attestation({ jobs: fail("Clippy (downstream meta)"), failedLanes: ["Clippy"] }),
  { core: false, meta: false, connect: false },
);
expectRule(
  "a Core row red",
  attestation({ jobs: fail("Main unit tests (core)"), failedLanes: ["Main unit tests"] }),
  { core: false, meta: false, connect: false },
);
expectRule(
  "a Core row cancelled",
  attestation({ jobs: fail("Clippy (core)", "cancelled"), failedLanes: ["Clippy"] }),
  { core: false, meta: false },
);
// Each job is judged on its own too, not only through the lanes the gate
// flagged: a Core row that failed in a lane the gate did not name still
// refuses, beside a flagged Connect row.
expectRule(
  "a Core row red in a lane the gate did not flag",
  attestation({
    jobs: GREEN.map((entry) =>
      ["Format + governance", "Main unit tests (connect[console])"].includes(entry.name) ? { ...entry, conclusion: "failure" } : entry,
    ),
    failedLanes: ["Main unit tests"],
  }),
  { core: false, meta: false },
);
expectRule(
  "a repository-wide job red",
  attestation({ jobs: fail("Format + governance"), failedLanes: ["Format + governance"] }),
  { core: false, meta: false },
);
const connectRed = fail("Main unit tests (connect[console])");
expectRule(
  "a job that ran with no product",
  attestation({ jobs: [...connectRed, job("Mystery lane", "success", null)], failedLanes: ["Main unit tests"] }),
  { core: false, meta: false },
);
expectRule(
  "a job with an unknown product",
  attestation({ jobs: [...connectRed, job("Clippy (other)", "success", "other")], failedLanes: ["Main unit tests"] }),
  { core: false, meta: false },
);
expectRule(
  "a flagged lane without a failed job",
  attestation({ jobs: connectRed, failedLanes: ["Main unit tests", "Bazel graph check"] }),
  { core: false, meta: false },
);
expectRule(
  "a flagged lane the table does not know",
  attestation({ jobs: connectRed, failedLanes: ["Main unit tests", "New lane"] }),
  { core: false, meta: false },
);
expectRule(
  "a Core lane skipped while the gate required it",
  attestation({
    jobs: [...connectRed, job("Python + TypeScript SDK suites", "skipped", "core")],
    failedLanes: ["Main unit tests", "Python + TypeScript SDK suites"],
  }),
  { core: false, meta: false },
);
expectRule(
  "a plan error",
  attestation({ jobs: connectRed, failedLanes: ["Main unit tests"], planErrors: 1 }),
  { core: false, meta: false },
);
expectRule(
  "an unknown plan-error count",
  attestation({ jobs: connectRed, failedLanes: ["Main unit tests"], planErrors: null }),
  { core: false, meta: false },
);
expectRule(
  "a release-projection plan",
  attestation({ jobs: connectRed, failedLanes: ["Main unit tests"], mode: "release-projection" }),
  { core: false, meta: false },
);
expectRule(
  "no flagged lane",
  attestation({ jobs: connectRed, failedLanes: [] }),
  { core: false, meta: false },
);
expectRule(
  "another evidence version",
  attestation({ jobs: connectRed, failedLanes: ["Main unit tests"], version: EVIDENCE_VERSION + 1 }),
  { core: false, meta: false },
);
expectRule(
  "no product evidence",
  { schema_version: 4, validation_result: "failure" },
  { core: false, meta: false, connect: false },
);
expectRule(
  "a result that is neither",
  attestation({ jobs: connectRed, failedLanes: ["Main unit tests"], result: "unknown" }),
  { core: false, meta: false },
);
assert.equal(verdict(attestation(), "other").accepted, false, "an unknown product refuses");
assert.match(
  verdict(attestation({ jobs: connectRed, failedLanes: ["Main unit tests"] }), "core").reasons.join(" "),
  /Main unit tests \(connect\[console\]\) \(connect, failure\)/,
  "an accepted run names the failed rows",
);

// --- The judge ----------------------------------------------------------------

// A run of commit R is judged by R's first parent's copy of this module (the
// release gates read it with `git show`), as reused CI evidence is: R cannot
// certify its own red run with an edited job-to-product table. The copy is
// told what R changed against that parent (`git diff --name-status
// --no-renames`: a status and a path a line, a rename as a deletion and an
// addition) and refuses when R changed what decides the evidence (this
// module, the planner and every module it imports, the data they read, the
// products file, ci.yml's gate), added, deleted or retyped a package manifest
// (a package's location decides its product), or when nobody told it.
{
  const red = attestation({ jobs: connectRed, failedLanes: ["Main unit tests"] });
  assert.deepEqual(
    [...EVIDENCE_INPUTS].sort(),
    [
      ".github/workflows/ci.yml",
      "ci/products.json",
      "scripts/ci-cargo-lanes.mjs",
      "scripts/ci-hook-coverage.mjs",
      "scripts/ci-non-rust-readers.json",
      "scripts/ci-non-rust-readers.mjs",
      "scripts/ci-product-evidence.mjs",
      "scripts/ci-products.mjs",
      "scripts/ci-release-evidence.mjs",
      "scripts/release-projection-only.mjs",
      "scripts/release-version-pins.mjs",
      "scripts/rust-test-selector.mjs",
    ],
    "the inputs that decide a run's product evidence",
  );
  // Every module the planner imports, directly or through another, is one
  // of them: ci-hook-coverage.mjs, for one, decides which packages each
  // product's closure-tests rows select. The reader imports no file of the
  // repository: the gates load the parent's copy alone, from a temporary
  // directory, where a relative import would fail and leave every red run
  // waiting for a green one.
  const relativeImports = (file) =>
    [...readFileSync(file, "utf8").matchAll(/(?:\bfrom\s+|\bimport\s*\(\s*|^\s*import\s+)["'](\.{1,2}\/[^"']+)["']/gm)].map(
      (match) => resolve(dirname(file), match[1]),
    );
  const seen = new Set();
  const pending = [resolve(here, "ci-cargo-lanes.mjs")];
  while (pending.length > 0) {
    const file = pending.pop();
    if (seen.has(file)) continue;
    seen.add(file);
    pending.push(...relativeImports(file));
  }
  const closure = [...seen].map((file) => relative(resolve(here, ".."), file)).sort();
  assert.ok(closure.includes("scripts/ci-hook-coverage.mjs") && closure.length >= 5, `the planner's imports: ${closure.join(", ")}`);
  for (const module of closure) {
    assert.ok(EVIDENCE_INPUTS.includes(module), `the planner imports ${module}, which decides the evidence: an evidence input`);
  }
  assert.deepEqual(relativeImports(resolve(here, "ci-product-evidence.mjs")), [], "the reader imports no file of the repository");
  assert.equal(acceptance(red, "core", { changedPaths: [] }).accepted, true, "a commit that changed nothing the evidence reads");
  assert.equal(acceptance(red, "meta", { changedPaths: ["M\tmeta/README.md"] }).accepted, true, "a commit that changed other files");
  for (const options of [undefined, {}, { changedPaths: null }, { changedPaths: "scripts/x.mjs" }]) {
    const { accepted, reasons } = acceptance(red, "core", options);
    assert.equal(accepted, false, `unknown changes refuse (${JSON.stringify(options)})`);
    assert.match(reasons.join(" "), /changes against its first parent are unknown/);
  }
  for (const input of EVIDENCE_INPUTS) {
    for (const product of ["core", "meta"]) {
      const { accepted, reasons } = acceptance(red, product, { changedPaths: ["M\tcrates/meerkat-core/src/lib.rs", `M\t${input}`] });
      assert.equal(accepted, false, `a commit that changes ${input} refuses ${product}`);
      assert.match(reasons.join(" "), new RegExp(`changes ${input.replaceAll(".", "\\.")}`));
    }
  }
  // A release bump modifies manifests and the lock: no package moved.
  assert.equal(
    acceptance(red, "core", { changedPaths: ["M\tCargo.toml", "M\tCargo.lock", "M\tmeta/crates/meerkat-meta/Cargo.toml"] }).accepted,
    true,
    "a commit that modifies package manifests",
  );
  for (const [label, lines, reason] of [
    ["an input renamed away", ["D\tci/products.json", "A\tci/products-renamed.json"], /changes ci\/products\.json/],
    ["an input renamed in", ["D\tscripts/ci-old-planner.mjs", "A\tscripts/ci-cargo-lanes.mjs"], /changes scripts\/ci-cargo-lanes\.mjs/],
    [
      "a Core package moved under a product's root",
      ["D\tcrates/meerkat-moved/Cargo.toml", "A\tmeta/crates/meerkat-moved/Cargo.toml", "A\tmeta/crates/meerkat-moved/src/lib.rs"],
      /deletes the package manifest crates\/meerkat-moved\/Cargo\.toml/,
    ],
    ["a package added", ["A\tconnect/crates/meerkat-new/Cargo.toml"], /adds the package manifest connect\/crates\/meerkat-new\/Cargo\.toml/],
    ["a manifest retyped", ["T\tcrates/meerkat-core/Cargo.toml"], /package manifest crates\/meerkat-core\/Cargo\.toml/],
    ["a bare path", ["crates/meerkat-core/src/lib.rs"], /no status and path the reader can read/],
    ["a quoted path", ['M\t"crates/caf\\303\\251.rs"'], /no status and path the reader can read/],
    ["a rename with its score", ["R100\tci/products.json\tci/products-renamed.json"], /no status and path the reader can read/],
  ]) {
    for (const product of ["core", "meta"]) {
      const { accepted, reasons } = acceptance(red, product, { changedPaths: lines });
      assert.equal(accepted, false, `${label} refuses ${product}`);
      assert.match(reasons.join(" "), reason, `${label}: ${reasons.join("; ")}`);
    }
  }
}

// --- The record -------------------------------------------------------------

{
  const rowProducts = {
    clippy: [{ name: "core", product: "core" }, { name: "downstream meta", product: "meta", downstream: true }],
    main_unit: [{ name: "core", product: "core" }, { name: "connect[console]", product: "connect" }],
    rustdoc: [{ name: "meta, 2 crates", features: "all", product: "meta" }],
    closure_tests: [{ name: "tests odd", product: null }],
    retired_lane: [{ name: "x", product: "core" }],
  };
  const listed = [
    { name: "Clippy (core)", conclusion: "success" },
    { name: "Clippy (downstream meta)", conclusion: "failure" },
    { name: "Main unit tests (connect[console])", conclusion: "failure" },
    { name: "Rustdoc (meta, 2 crates, all features)", conclusion: "success" },
    { name: "Closure tests (tests odd)", conclusion: "success" },
    { name: "Bounded TLC audits (audits-q)", conclusion: "success" },
    { name: "Published floor (connect)", conclusion: "success" },
    { name: "Published floor (other)", conclusion: "success" },
    { name: "Connect packaging, host adapters, SDK, Console panel and docs", conclusion: "success" },
    { name: "Unknown job", conclusion: null },
    { name: GATE_JOB, conclusion: null },
  ];
  const evidence = recordEvidence({ rowProducts, jobs: listed, failedLanes: ["Clippy"], planErrors: 0 });
  assert.equal(evidence.version, EVIDENCE_VERSION);
  assert.deepEqual(evidence.failed_lanes, ["Clippy"]);
  assert.equal(evidence.plan_errors, 0);
  const of = Object.fromEntries(evidence.jobs.map((entry) => [entry.name, entry]));
  assert.ok(!(GATE_JOB in of), "the gate is never a row");
  assert.deepEqual(of["Clippy (core)"], job("Clippy (core)", "success", "core"));
  assert.deepEqual(of["Clippy (downstream meta)"], job("Clippy (downstream meta)", "failure", "meta", true));
  assert.equal(of["Main unit tests (connect[console])"].product, "connect");
  assert.equal(of["Rustdoc (meta, 2 crates, all features)"].product, "meta");
  assert.equal(of["Closure tests (tests odd)"].product, null, "a row with no product stays unknown");
  assert.equal(of["Bounded TLC audits (audits-q)"].product, "core");
  assert.equal(of["Published floor (connect)"].product, "connect");
  assert.equal(of["Published floor (other)"].product, null, "a floor row of no product stays unknown");
  assert.equal(of["Connect packaging, host adapters, SDK, Console panel and docs"].product, "connect");
  assert.deepEqual(of["Unknown job"], job("Unknown job", "pending", null));
  const recorded = acceptance({ validation_result: "failure", plan: { mode: "workspace" }, product_evidence: evidence }, "core", { changedPaths: [] });
  assert.equal(recorded.accepted, false, "a recorded downstream failure refuses Core");
  assert.match(recorded.reasons.join(" "), /core depends on job Clippy \(downstream meta\)/, "for that failure");
  // Two rows that render one job name with different products: unknown.
  const shared = recordEvidence({
    rowProducts: {
      main_unit: [{ name: "x", product: "core" }],
      main_archive_run: [{ name: "x", product: "connect" }, { name: "y", product: "meta" }, { name: "y", product: "meta" }],
    },
    jobs: [{ name: "Main unit tests (x)", conclusion: "success" }, { name: "Main unit tests (y)", conclusion: "success" }],
    failedLanes: [],
    planErrors: 0,
  });
  assert.deepEqual(shared.jobs.map((entry) => entry.product), [null, "meta"], "a job name two rows of other products share is unknown");
}

// --- Unplanned waves ----------------------------------------------------------

// GitHub lists a lane job its `if:` skipped under the job's unexpanded name
// (run 42615640098: `Clippy (${{ matrix.name }})`). The record marks it an
// unplanned wave when the plan's count for one of the jobs that render that
// name is 0, so a red row of a product no release depends on, next to an
// empty rest wave, is still judged; with no zero count it stays unknown.
{
  const rowProducts = {
    closure_tests: [{ name: "tests connect 1/2", product: "connect" }, { name: "tests core 1/9", product: "core" }],
  };
  const listed = [
    { name: "Change classification", conclusion: "success" },
    { name: "Closure tests (tests connect 1/2)", conclusion: "failure" },
    { name: "Closure tests (tests core 1/9)", conclusion: "success" },
    { name: "Closure tests (${{ matrix.name }})", conclusion: "skipped" },
  ];
  const record = (waveCounts) =>
    recordEvidence({ rowProducts, jobs: listed, failedLanes: ["Closure tests"], planErrors: 0, waveCounts });
  const restEmpty = record({ "closure-tests": 2, "closure-tests-rest": 0 });
  const skipped = restEmpty.jobs.find((entry) => entry.name.includes("${{"));
  assert.deepEqual(skipped, { name: "Closure tests (${{ matrix.name }})", conclusion: "skipped", product: null, downstream: false, unplanned: true });
  const judged = (evidence) =>
    Object.fromEntries(
      ["core", "meta"].map((product) => [
        product,
        acceptance({ validation_result: "failure", plan: { mode: "workspace" }, product_evidence: evidence }, product, { changedPaths: [] }).accepted,
      ]),
    );
  assert.deepEqual(judged(restEmpty), { core: true, meta: true }, "a Connect row red beside an empty rest wave");
  for (const counts of [{ "closure-tests": 2, "closure-tests-rest": 1 }, {}, { "closure-tests": Number.NaN, "closure-tests-rest": Number.NaN }]) {
    const evidence = record(counts);
    assert.equal(evidence.jobs.find((entry) => entry.name.includes("${{")).unplanned, undefined, `no zero count: ${JSON.stringify(counts)}`);
    assert.deepEqual(judged(evidence), { core: false, meta: false }, "an unknown skipped job in a flagged lane refuses");
  }
  // Only a skipped job is a wave the plan did not run.
  const ran = recordEvidence({
    rowProducts,
    jobs: [{ name: "Closure tests (${{ matrix.name }})", conclusion: "failure" }],
    failedLanes: ["Closure tests"],
    planErrors: 0,
    waveCounts: { "closure-tests-rest": 0 },
  });
  assert.equal(ran.jobs[0].unplanned, undefined, "a job that ran is never an unplanned wave");
  // Two jobs render "Main unit tests (...)": either one's zero count counts.
  const archive = recordEvidence({
    rowProducts: {},
    jobs: [{ name: "Main unit tests (${{ matrix.name }})", conclusion: "skipped" }],
    failedLanes: [],
    planErrors: 0,
    waveCounts: { "main-unit": 3, "main-unit-rest": 2, "main-unit-archive-run": 0 },
  });
  assert.equal(archive.jobs[0].unplanned, true, "the archived run lane's empty wave");
}

// A wave the plan DID run is listed the same way when a job it needs did not
// succeed: `main-unit-archive-run` needs the archive builds, so one failed
// or capped build row skips its whole matrix, every package's rows. A
// like-named wave the plan did not run must not take that one with it, so at
// most as many skipped jobs of a name are unplanned as the name has jobs
// with a zero count. The others stay unknown, which refuses their lane.
{
  const wave = "Main unit tests (${{ matrix.name }})";
  const judged = (evidence, product) =>
    acceptance({ validation_result: "failure", plan: { mode: "workspace" }, product_evidence: evidence }, product, { changedPaths: [] });
  const marks = (evidence, name = wave) => evidence.jobs.filter((entry) => entry.name === name).map((entry) => entry.unplanned === true);

  // The rest wave is empty; the archived run wave was planned and skipped
  // with one of its builds, a row of another product's package, so the
  // archived tests of Core's package did not run either.
  const lost = recordEvidence({
    rowProducts: {
      main_unit: [{ name: "core 1/3", product: "core" }],
      main_archive_build: [{ name: "connect-x", product: "connect" }, { name: "core-y", product: "core" }],
      main_archive_run: [
        { name: "connect-x 1/2", product: "connect" },
        { name: "connect-x 2/2", product: "connect" },
        { name: "core-y 1/2", product: "core" },
        { name: "core-y 2/2", product: "core" },
      ],
    },
    jobs: [
      { name: "Change classification", conclusion: "success" },
      { name: "Main unit tests (core 1/3)", conclusion: "success" },
      { name: "Main unit build (connect-x)", conclusion: "failure" },
      { name: "Main unit build (core-y)", conclusion: "success" },
      { name: wave, conclusion: "skipped" },
      { name: wave, conclusion: "skipped" },
    ],
    failedLanes: ["Main unit tests"],
    planErrors: 0,
    waveCounts: { "main-unit": 1, "main-unit-rest": 0, "main-unit-archive-build": 2, "main-unit-archive-run": 4 },
  });
  for (const product of ["core", "meta"]) {
    const verdict = judged(lost, product);
    assert.equal(verdict.accepted, false, `${product}: a planned wave skipped with its build is no unplanned wave`);
    assert.ok(
      verdict.reasons.includes(`lane Main unit tests: ${product} depends on job ${wave} (skipped)`),
      `${product}: ${verdict.reasons.join("; ")}`,
    );
  }
  assert.deepEqual(marks(lost), [true, false], "one zero count marks one of two like-named skipped waves");

  // No archived lanes and an empty rest wave: both like-named waves are
  // unplanned, and a red row of Connect's is judged as before.
  const empty = recordEvidence({
    rowProducts: { main_unit: [{ name: "connect 1/2", product: "connect" }, { name: "connect 2/2", product: "connect" }] },
    jobs: [
      { name: "Change classification", conclusion: "success" },
      { name: "Main unit tests (connect 1/2)", conclusion: "failure" },
      { name: "Main unit tests (connect 2/2)", conclusion: "success" },
      { name: wave, conclusion: "skipped" },
      { name: wave, conclusion: "skipped" },
      { name: "Main unit build (${{ matrix.name }})", conclusion: "skipped" },
    ],
    failedLanes: ["Main unit tests"],
    planErrors: 0,
    waveCounts: { "main-unit": 2, "main-unit-rest": 0, "main-unit-archive-build": 0, "main-unit-archive-run": 0 },
  });
  assert.deepEqual(marks(empty), [true, true], "two zero counts mark two");
  assert.deepEqual(marks(empty, "Main unit build (${{ matrix.name }})"), [true]);
  assert.deepEqual([judged(empty, "core").accepted, judged(empty, "meta").accepted], [true, true], "a Connect row red beside two empty waves");

  // Counted, not guessed: a third listed wave, an unread count, and a name
  // that two jobs render.
  const listed = (name, count) => Array.from({ length: count }, () => ({ name, conclusion: "skipped" }));
  const marked = (name, count, waveCounts) =>
    marks(recordEvidence({ rowProducts: {}, jobs: listed(name, count), failedLanes: [], planErrors: 0, waveCounts }), name);
  assert.deepEqual(marked(wave, 3, { "main-unit": 0, "main-unit-rest": 0, "main-unit-archive-run": 2 }), [true, true, false]);
  assert.deepEqual(marked(wave, 3, { "main-unit": 0, "main-unit-rest": 0, "main-unit-archive-run": 0 }), [true, true, true]);
  assert.deepEqual(marked(wave, 2, {}), [false, false], "an unread count marks none");
  assert.deepEqual(marked(wave, 2, { "main-unit": Number.NaN, "main-unit-rest": 0 }), [true, false]);
  assert.deepEqual(marked("Clippy (${{ matrix.name }})", 2, { clippy: 0, "clippy-rest": 4 }), [true, false]);
  assert.deepEqual(marked("Clippy (${{ matrix.name }})", 2, { clippy: 0, "clippy-rest": 0 }), [true, true]);
}

// The two ways a planned wave of the main unit lane comes to be listed
// skipped under the unexpanded name, each beside a like-named wave the plan
// left out, and what must refuse them. The lanes are the ones the gate's own
// lane check flags for such an attempt, and the gate fails for a cancelled
// row as for a failed one, so each way is judged with both conclusions.
// 1. Skipped with its build: the archived run wave after an archive build row
//    of another product's package ended at its cap or failed, while the rest
//    wave holds no row. Today the one archived package is Core's (below), so
//    this takes a package nobody archives yet.
// 2. Never created: the rest wave of a plan without archived lanes, when the
//    attempt was cancelled before GitHub made its rows and the gate job was
//    then run again alone, or the failed jobs were. Its rows, Core's among
//    them, never ran. This needs nothing that is not there today.
{
  const wave = "Main unit tests (${{ matrix.name }})";
  const builds = "Main unit build (${{ matrix.name }})";
  const green = (...names) => names.map((name) => ({ name, conclusion: "success" }));
  const first = [
    { name: "core+1", product: "core" },
    { name: "core+2", product: "core" },
    { name: "meta part 1 of 3", product: "meta" },
    { name: "connect[console]", product: "connect" },
  ];
  const rest = [{ name: "core+3", product: "core" }, { name: "core+4", product: "core" }];
  const mob = { build: [{ name: "mob", product: "core" }], run: [{ name: "mob 1/2", product: "core" }, { name: "mob 2/2", product: "core" }] };
  const archived = (product) => ({
    build: [...mob.build, { name: `${product}-archive`, product }],
    run: [...mob.run, { name: `${product}-archive 1/2`, product }, { name: `${product}-archive 2/2`, product }],
  });
  const firstWave = green("Change classification", "Main unit tests (core+1)", "Main unit tests (core+2)", "Main unit tests (meta part 1 of 3)");
  const connectRow = (conclusion) => ({ name: "Main unit tests (connect[console])", conclusion });
  const skipped = (name) => ({ name, conclusion: "skipped" });

  // Skipped with its build: the first wave ran, the rest wave holds no row
  // (one unplanned wave), the archive of `product` ended `conclusion`, and the
  // archived run wave was skipped with it (one planned wave).
  const withItsBuild = (product, conclusion) => ({
    rowProducts: { main_unit: first, main_archive_build: archived(product).build, main_archive_run: archived(product).run },
    jobs: [
      ...firstWave,
      connectRow("success"),
      ...green("Main unit build (mob)"),
      { name: `Main unit build (${product}-archive)`, conclusion },
      skipped(wave),
      skipped(wave),
    ],
    failedLanes: ["Main unit tests"],
    waveCounts: { "main-unit": 4, "main-unit-rest": 0, "main-unit-archive-build": 2, "main-unit-archive-run": 4 },
  });
  // Never created: no archived lanes (their two jobs listed skipped, both
  // unplanned), the first wave ran with Connect's row ending `conclusion`, and
  // the planned rest wave is listed as `created` under the unexpanded name.
  const neverCreated = (conclusion, created = "skipped") => ({
    rowProducts: { main_unit: [...first, ...rest] },
    jobs: [...firstWave, connectRow(conclusion), skipped(builds), skipped(wave), { name: wave, conclusion: created }],
    failedLanes: ["Main unit tests (packed shards)", "Main unit tests"],
    waveCounts: { "main-unit": 4, "main-unit-rest": 2, "main-unit-archive-build": 0, "main-unit-archive-run": 0 },
  });
  const cases = {
    "skipped with a Meta archive build at its cap": withItsBuild("meta", "cancelled"),
    "skipped with a Meta archive build that failed": withItsBuild("meta", "failure"),
    "skipped with a Connect archive build at its cap": withItsBuild("connect", "cancelled"),
    "skipped with a Connect archive build that failed": withItsBuild("connect", "failure"),
    "never created, Connect's row cancelled": neverCreated("cancelled"),
    "never created, Connect's row failed": neverCreated("failure"),
    // What refused before and still does.
    "never created and listed cancelled": neverCreated("cancelled", "cancelled"),
    "never created, and no other row of the lane unsuccessful": neverCreated("success"),
    "never created, with the archived lanes planned (no zero count of the name)": {
      rowProducts: { main_unit: [...first, ...rest], main_archive_build: mob.build, main_archive_run: mob.run },
      jobs: [
        ...firstWave,
        connectRow("cancelled"),
        ...green("Main unit build (mob)", "Main unit tests (mob 1/2)", "Main unit tests (mob 2/2)"),
        skipped(wave),
      ],
      failedLanes: ["Main unit tests (packed shards)", "Main unit tests"],
      waveCounts: { "main-unit": 4, "main-unit-rest": 2, "main-unit-archive-build": 1, "main-unit-archive-run": 2 },
    },
    "skipped with Core's own archive build at its cap": {
      rowProducts: { main_unit: first, main_archive_build: mob.build, main_archive_run: mob.run },
      jobs: [...firstWave, connectRow("success"), { name: "Main unit build (mob)", conclusion: "cancelled" }, skipped(wave), skipped(wave)],
      failedLanes: ["Main unit tests"],
      waveCounts: { "main-unit": 4, "main-unit-rest": 0, "main-unit-archive-build": 1, "main-unit-archive-run": 2 },
    },
    "skipped with a Meta archive build at its cap, every wave holding rows": {
      rowProducts: { main_unit: [...first, ...rest], main_archive_build: archived("meta").build, main_archive_run: archived("meta").run },
      jobs: [
        ...firstWave,
        connectRow("success"),
        ...green("Main unit tests (core+3)", "Main unit tests (core+4)", "Main unit build (mob)"),
        { name: "Main unit build (meta-archive)", conclusion: "cancelled" },
        skipped(wave),
      ],
      failedLanes: ["Main unit tests"],
      waveCounts: { "main-unit": 4, "main-unit-rest": 2, "main-unit-archive-build": 2, "main-unit-archive-run": 4 },
    },
    // What was accepted before and still is: nothing planned is missing.
    "a Connect row cancelled, the other waves all unplanned": {
      rowProducts: { main_unit: first },
      jobs: [...firstWave, connectRow("cancelled"), skipped(builds), skipped(wave), skipped(wave)],
      failedLanes: ["Main unit tests (packed shards)", "Main unit tests"],
      waveCounts: { "main-unit": 4, "main-unit-rest": 0, "main-unit-archive-build": 0, "main-unit-archive-run": 0 },
    },
    "a Connect row cancelled, every wave listed by its rows": {
      rowProducts: { main_unit: [...first, ...rest], main_archive_build: mob.build, main_archive_run: mob.run },
      jobs: [
        ...firstWave,
        connectRow("cancelled"),
        ...green("Main unit tests (core+3)", "Main unit tests (core+4)", "Main unit build (mob)", "Main unit tests (mob 1/2)", "Main unit tests (mob 2/2)"),
      ],
      failedLanes: ["Main unit tests (packed shards)", "Main unit tests"],
      waveCounts: { "main-unit": 4, "main-unit-rest": 2, "main-unit-archive-build": 1, "main-unit-archive-run": 2 },
    },
  };
  const accepted = Object.fromEntries(
    Object.entries(cases).map(([label, attempt]) => {
      const evidence = recordEvidence({ ...attempt, planErrors: 0 });
      const verdict = (product) =>
        acceptance({ validation_result: "failure", plan: { mode: "workspace" }, product_evidence: evidence }, product, { changedPaths: [] }).accepted;
      return [label, `core ${verdict("core")}, meta ${verdict("meta")}, connect ${verdict("connect")}`];
    }),
  );
  const refused = "core false, meta false, connect false";
  assert.deepEqual(accepted, {
    "skipped with a Meta archive build at its cap": refused,
    "skipped with a Meta archive build that failed": refused,
    "skipped with a Connect archive build at its cap": refused,
    "skipped with a Connect archive build that failed": refused,
    "never created, Connect's row cancelled": refused,
    "never created, Connect's row failed": refused,
    "never created and listed cancelled": refused,
    "never created, and no other row of the lane unsuccessful": refused,
    "never created, with the archived lanes planned (no zero count of the name)": refused,
    "skipped with Core's own archive build at its cap": refused,
    "skipped with a Meta archive build at its cap, every wave holding rows": refused,
    "a Connect row cancelled, the other waves all unplanned": "core true, meta true, connect false",
    "a Connect row cancelled, every wave listed by its rows": "core true, meta true, connect false",
  });
}

// --- The archived unit lanes are Core's ----------------------------------------

// One archive build row that fails or ends at its cap skips the whole archived
// run wave, every package's rows, and the record tells that wave from a
// like-named one the plan left out by their number alone. While every
// archived package is Core's, the build row itself refuses Core's and Meta's
// releases, whatever the record makes of the skipped wave. A package of
// another product in the planner's ARCHIVED_UNIT_LANES would rest those
// releases on the count alone, so adding one fails here first.
{
  const root = resolve(here, "..");
  const products = loadProducts();
  const members = /^members = \[\n((?:.*\n)*?)\]/m.exec(readFileSync(resolve(root, "Cargo.toml"), "utf8"));
  assert.ok(members, "the root manifest lists the workspace's members");
  const manifestOf = new Map();
  for (const [, pattern] of members[1].matchAll(/^\s*"([^"]+)"/gm)) {
    const directories = pattern.endsWith("/*")
      ? readdirSync(resolve(root, pattern.slice(0, -2)), { withFileTypes: true })
          .filter((entry) => entry.isDirectory())
          .map((entry) => `${pattern.slice(0, -2)}/${entry.name}`)
      : [pattern];
    for (const directory of directories) {
      let manifest;
      try {
        manifest = readFileSync(resolve(root, directory, "Cargo.toml"), "utf8");
      } catch {
        continue;
      }
      const name = /^\[package\]\n(?:[^[\n].*\n|\n)*?name = "([^"]+)"/m.exec(manifest)?.[1];
      if (name) manifestOf.set(name, `${directory}/Cargo.toml`);
    }
  }
  assert.ok(ARCHIVED_UNIT_LANES.length > 0, "the planner archives a unit lane");
  for (const lane of ARCHIVED_UNIT_LANES) {
    const manifest = manifestOf.get(lane.package);
    assert.ok(manifest, `the archived unit package ${lane.package} is a member of the workspace`);
    assert.equal(productOfPath(manifest, products), "core", `the archived unit package ${lane.package} (${manifest}) is not Core's`);
  }
  // The check tells the products apart: one member of each resolves to it.
  assert.deepEqual(
    ["meerkat-mob", "meerkat-meta", "meerkat-connect"].map((name) => productOfPath(manifestOf.get(name) ?? "", products)),
    ["core", "meta", "connect"],
  );
}

// --- The job listing -----------------------------------------------------------

{
  const calls = [];
  const sleeps = [];
  const answers = (list) => (args) => {
    calls.push(args);
    return list.shift();
  };
  const ok = { status: 0, stdout: '{"name":"Clippy (core)","conclusion":"success"}\n{"name":"CI gate","conclusion":null}\n', stderr: "" };
  const listed = listAttemptJobs({
    repository: "o/r",
    runId: 42,
    attempt: 2,
    delays: [5, 10, 20],
    run: answers([{ status: 1, stdout: "", stderr: "gh: HTTP 502: Bad Gateway" }, { status: 1, stdout: "", stderr: "HTTP 503" }, ok]),
    sleep: (seconds) => sleeps.push(seconds),
  });
  assert.deepEqual(listed, [{ name: "Clippy (core)", conclusion: "success" }, { name: "CI gate", conclusion: null }]);
  assert.deepEqual(sleeps, [5, 10], "a server error is retried after each delay");
  assert.deepEqual(calls[0], ["api", "--paginate", "repos/o/r/actions/runs/42/attempts/2/jobs?per_page=30", "--jq", ".jobs[] | {name, conclusion}"]);
  assert.throws(
    () => listAttemptJobs({ repository: "o/r", runId: 42, attempt: 2, delays: [5], run: answers([{ status: 1, stdout: "", stderr: "HTTP 404: Not Found" }]), sleep: () => {} }),
    /HTTP 404/,
    "any other failure fails at once",
  );
  assert.throws(
    () =>
      listAttemptJobs({
        repository: "o/r",
        runId: 42,
        attempt: 2,
        delays: [5],
        run: answers([{ status: 1, stdout: "", stderr: "HTTP 502" }, { status: 1, stdout: "", stderr: "HTTP 502" }]),
        sleep: () => {},
      }),
    /HTTP 502/,
    "a server error after the last retry fails",
  );
}

// --- The artifact reader ---------------------------------------------------

// A zip archive of the given files, each stored or deflated.
function zip(files) {
  const locals = [];
  const central = [];
  let offset = 0;
  for (const [name, text, method] of files) {
    const raw = Buffer.from(text);
    const body = method === 8 ? deflateRawSync(raw) : raw;
    const nameBytes = Buffer.from(name);
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(method, 8);
    local.writeUInt32LE(body.length, 18);
    local.writeUInt32LE(raw.length, 22);
    local.writeUInt16LE(nameBytes.length, 26);
    const header = Buffer.alloc(46);
    header.writeUInt32LE(0x02014b50, 0);
    header.writeUInt16LE(20, 4);
    header.writeUInt16LE(20, 6);
    header.writeUInt16LE(method, 10);
    header.writeUInt32LE(body.length, 20);
    header.writeUInt32LE(raw.length, 24);
    header.writeUInt16LE(nameBytes.length, 28);
    header.writeUInt32LE(offset, 42);
    locals.push(local, nameBytes, body);
    central.push(header, nameBytes);
    offset += local.length + nameBytes.length + body.length;
  }
  const directory = Buffer.concat(central);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(files.length, 8);
  end.writeUInt16LE(files.length, 10);
  end.writeUInt32LE(directory.length, 12);
  end.writeUInt32LE(offset, 16);
  return Buffer.concat([...locals, directory, end]);
}
{
  const record = JSON.stringify(attestation());
  for (const method of [0, 8]) {
    const archive = zip([["other.txt", "x", 0], ["attestation.json", record, method]]);
    assert.equal(readZipEntry(archive, "attestation.json").toString("utf8"), record, `zip method ${method}`);
    assert.equal(readZipEntry(archive.buffer.slice(archive.byteOffset, archive.byteOffset + archive.length), "attestation.json").toString("utf8"), record, "an ArrayBuffer download");
  }
  assert.throws(() => readZipEntry(zip([["other.txt", "x", 0]]), "attestation.json"), /not in the archive/);
  assert.throws(() => readZipEntry(Buffer.from("not a zip archive at all, not even close"), "attestation.json"), /not a zip archive/);
}

// --- The artifact lookup ---------------------------------------------------

{
  const commit = "0123456789abcdef0123456789abcdef01234567";
  const record = attestation({ jobs: fail("Main unit tests (connect[console])"), failedLanes: ["Main unit tests"] });
  const calls = [];
  const github = (artifacts) => ({
    rest: {
      actions: {
        listWorkflowRunArtifacts: async (params) => {
          calls.push(["list", params]);
          return { data: { artifacts } };
        },
        downloadArtifact: async (params) => {
          calls.push(["download", params]);
          return { data: zip([["attestation.json", JSON.stringify(record), 8]]) };
        },
      },
    },
  });
  const name = `meerkat-ci-attestation-${commit}-2`;
  const found = await attestationOfRun(github([{ id: 7, name, expired: false }]), { owner: "o", repo: "r", runId: 42, attempt: 2, commit });
  assert.deepEqual(found, record, "the attempt's attestation");
  assert.deepEqual(calls[0], ["list", { owner: "o", repo: "r", run_id: 42, name, per_page: 100 }]);
  assert.deepEqual(calls[1], ["download", { owner: "o", repo: "r", artifact_id: 7, archive_format: "zip" }]);
  assert.equal(
    await attestationOfRun(github([{ id: 7, name, expired: true }]), { owner: "o", repo: "r", runId: 42, attempt: 2, commit }),
    null,
    "an expired attestation is none",
  );
  assert.equal(
    await attestationOfRun(github([{ id: 8, name: `meerkat-ci-attestation-${commit}-1`, expired: false }]), {
      owner: "o",
      repo: "r",
      runId: 42,
      attempt: 2,
      commit,
    }),
    null,
    "another attempt's attestation is none",
  );
}

console.log("ci-product-evidence contracts hold");
