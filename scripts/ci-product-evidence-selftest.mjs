#!/usr/bin/env node
// Self-test for scripts/ci-product-evidence.mjs: the product rule each
// release gate applies to a failed exact-main CI run, the record the CI gate
// writes, the artifact reader, and the tables that join ci.yml's jobs and
// the gate's lane names to products, checked against ci.yml itself. No
// network.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { deflateRawSync } from "node:zlib";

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
function nameOf(key) {
  const name = /^ {4}name: (.+)$/m.exec(jobs.get(key) ?? "")?.[1];
  if (key !== "ratchets") return name;
  // Evidence records pushes only. The gate consistency test evaluates the
  // matrix and this suffix for every event and flag combination: only PRs
  // can have two legs; a push always has one `all` leg with no suffix.
  const suffix = "${{ matrix.part == 'contracts' && ' (contracts)' || matrix.part == 'drift' && ' (drift)' || '' }}";
  assert.ok(name?.endsWith(suffix), "the ratchets job adds a suffix only to split legs");
  return name.slice(0, -suffix.length);
}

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
    "TLC lane selftest": "core",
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
// the budget step does. What the record command reads is read from the
// record step's own block: the budget step of the same job names the delays
// too, so the job as a whole holding the line says nothing about this step.
const recordStep = (() => {
  const start = gateBlock.indexOf("      - name: Record each job's product\n");
  assert.ok(start >= 0, "the gate has the step that records each job's product");
  const next = gateBlock.indexOf("\n      - name: ", start + 1);
  return gateBlock.slice(start, next < 0 ? undefined : next);
})();
assert.ok(recordStep.includes("          node scripts/ci-product-evidence.mjs record --output "), "the step runs the record command");
assert.ok(recordStep.includes("          API_RETRY_DELAYS: 5 10 20\n"), "the record retries a server error");
assert.ok(recordStep.includes("          GH_TOKEN: ${{ github.token }}\n"), "the record can list the attempt's jobs");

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
  assert.deepEqual(
    shared.jobs.filter((entry) => entry.conclusion === "success").map((entry) => entry.product),
    [null, "meta"],
    "a job name two rows of other products share is unknown",
  );
}

// --- The rows the listing lacks ------------------------------------------------

// The plan names every row of every lane with its product (the planner's
// `row_products`), and the record walks them: a planned row that no listed
// job stands for is in the record as a row of its own that did not run, with
// its product. A release is then refused by a row of its own that never ran,
// and by none of another product's.
// GitHub lists a lane job without its rows under the job's unexpanded name
// (run 42615640098: `Clippy (${{ matrix.name }})`): a wave the plan gave no
// row, skipped by its `if:`; a wave skipped with a job it needs (the archived
// run wave after an archive build row failed or ended at its cap); a wave of
// an attempt cancelled before its rows were made. Nothing in the listing
// tells the three apart, and how a re-run lists the last was not seen: the
// one cancelled attempt read (run 46976023981, attempt 1) lists every such
// wave as cancelled. The record does not need to know. The entry names no
// row and is judged as none, and what the wave held is in the plan.
// Each attempt below is a plan's rows of the main unit lanes, a listing and
// the lanes the gate's own lane check flags for it.
{
  const wave = "Main unit tests (${{ matrix.name }})";
  const builds = "Main unit build (${{ matrix.name }})";
  const green = (...names) => names.map((name) => ({ name, conclusion: "success" }));
  const skipped = (name) => ({ name, conclusion: "skipped" });
  const row = (name, product) => ({ name, product });
  const first = [row("core+1", "core"), row("core+2", "core"), row("meta part 1 of 3", "meta"), row("connect[console]", "connect")];
  const rest = [row("core+3", "core"), row("core+4", "core")];
  const connectRest = [row("connect[host]", "connect"), row("connect[sdk]", "connect")];
  const mob = { build: [row("mob", "core")], run: [row("mob 1/2", "core"), row("mob 2/2", "core")] };
  const archive = (product) => ({
    build: [row(`${product}-archive`, product)],
    run: [row(`${product}-archive 1/2`, product), row(`${product}-archive 2/2`, product)],
  });
  const archived = (product) => ({ build: [...mob.build, ...archive(product).build], run: [...mob.run, ...archive(product).run] });
  const firstWave = green("Change classification", "Main unit tests (core+1)", "Main unit tests (core+2)", "Main unit tests (meta part 1 of 3)");
  const connectRow = (conclusion) => ({ name: "Main unit tests (connect[console])", conclusion });
  const bothLanes = ["Main unit tests (packed shards)", "Main unit tests"];

  // Skipped with its build: the first wave ran, the rest wave holds no row,
  // the archive of `product` ended `conclusion`, and the archived run wave,
  // which holds Core's rows too, was skipped with it.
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
  });
  // Never created: no archived lanes (their two jobs listed skipped), the
  // first wave ran with Connect's row ending `conclusion`, and the rest wave,
  // which holds `rows`, is listed as `created` under the unexpanded name, or
  // not at all (null).
  const neverCreated = (conclusion, created = "skipped", rows = rest) => ({
    rowProducts: { main_unit: [...first, ...rows] },
    jobs: [...firstWave, connectRow(conclusion), skipped(builds), skipped(wave), ...(created === null ? [] : [{ name: wave, conclusion: created }])],
    failedLanes: bothLanes,
  });
  const attempts = {
    // A planned wave skipped with its build, or never created, beside a
    // like-named wave the plan gave no row: Core's rows in it did not run.
    "skipped with a Meta archive build at its cap": withItsBuild("meta", "cancelled"),
    "skipped with a Meta archive build that failed": withItsBuild("meta", "failure"),
    "skipped with a Connect archive build at its cap": withItsBuild("connect", "cancelled"),
    "skipped with a Connect archive build that failed": withItsBuild("connect", "failure"),
    "never created, Connect's row cancelled": neverCreated("cancelled"),
    "never created, Connect's row failed": neverCreated("failure"),
    "never created and listed cancelled": neverCreated("cancelled", "cancelled"),
    "never created, and no other row of the lane unsuccessful": neverCreated("success"),
    "never created, with the archived lanes planned": {
      rowProducts: { main_unit: [...first, ...rest], main_archive_build: mob.build, main_archive_run: mob.run },
      jobs: [
        ...firstWave,
        connectRow("cancelled"),
        ...green("Main unit build (mob)", "Main unit tests (mob 1/2)", "Main unit tests (mob 2/2)"),
        skipped(wave),
      ],
      failedLanes: bothLanes,
    },
    "skipped with Core's own archive build at its cap": {
      rowProducts: { main_unit: first, main_archive_build: mob.build, main_archive_run: mob.run },
      jobs: [...firstWave, connectRow("success"), { name: "Main unit build (mob)", conclusion: "cancelled" }, skipped(wave), skipped(wave)],
      failedLanes: ["Main unit tests"],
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
    },
    // Nothing planned is missing.
    "a Connect row cancelled, the other waves all without rows": {
      rowProducts: { main_unit: first },
      jobs: [...firstWave, connectRow("cancelled"), skipped(builds), skipped(wave), skipped(wave)],
      failedLanes: bothLanes,
    },
    "a Connect row cancelled, every wave listed by its rows": {
      rowProducts: { main_unit: [...first, ...rest], main_archive_build: mob.build, main_archive_run: mob.run },
      jobs: [
        ...firstWave,
        connectRow("cancelled"),
        ...green("Main unit tests (core+3)", "Main unit tests (core+4)", "Main unit build (mob)", "Main unit tests (mob 1/2)", "Main unit tests (mob 2/2)"),
      ],
      failedLanes: bothLanes,
    },
    // A wave whose rows are another product's alone refuses no release of
    // Core or Meta, however GitHub lists the wave, and when it lists nothing.
    "never created, the wave's rows Connect's alone": neverCreated("cancelled", "skipped", connectRest),
    "never created and listed cancelled, the wave's rows Connect's alone": neverCreated("cancelled", "cancelled", connectRest),
    "never created and listed as failed, the wave's rows Connect's alone": neverCreated("cancelled", "failure", connectRest),
    "never created and not listed, the wave's rows Connect's alone": neverCreated("cancelled", null, connectRest),
    "never created, a Meta row and a Connect row in the wave": neverCreated("cancelled", "skipped", [
      row("meta part 2 of 3", "meta"),
      row("connect[host]", "connect"),
    ]),
    "the archived run wave of a Meta package alone, skipped with its build": {
      rowProducts: { main_unit: first, main_archive_build: archive("meta").build, main_archive_run: archive("meta").run },
      jobs: [...firstWave, connectRow("success"), { name: "Main unit build (meta-archive)", conclusion: "cancelled" }, skipped(wave), skipped(wave)],
      failedLanes: ["Main unit tests"],
    },
    // A planned row that is not in the listing refuses the releases that
    // depend on it. The listing alone says nothing of it.
    "never created and not listed": neverCreated("cancelled", null),
    "a planned row missing from a wave that is listed": {
      rowProducts: { main_unit: [...first, ...rest] },
      jobs: [...firstWave, connectRow("cancelled"), ...green("Main unit tests (core+3)"), skipped(builds), skipped(wave)],
      failedLanes: bothLanes,
    },
    "a Meta row missing from a wave that is listed": {
      rowProducts: { main_unit: [...first, row("core+3", "core"), row("meta part 2 of 3", "meta")] },
      jobs: [...firstWave, connectRow("cancelled"), ...green("Main unit tests (core+3)"), skipped(builds), skipped(wave)],
      failedLanes: bothLanes,
    },
    "a name the plan has twice and the listing once": {
      rowProducts: { main_unit: [row("x", "core"), row("connect[console]", "connect")], main_archive_run: [row("x", "core")] },
      jobs: [...green("Change classification", "Main unit tests (x)"), connectRow("cancelled"), skipped(builds)],
      failedLanes: bothLanes,
    },
    "a downstream row the listing lacks": {
      rowProducts: {
        clippy: [row("core", "core"), { name: "downstream meta", product: "meta", downstream: true }],
        main_unit: [row("connect[console]", "connect")],
      },
      jobs: [...green("Change classification", "Clippy (core)"), connectRow("failure")],
      failedLanes: ["Main unit tests"],
    },
    // A job outside the planned lanes that is listed without its rows is no
    // such wave: the plan lists no rows for it, so nothing stands for what
    // it held, and it is judged as any other job that did not succeed.
    "a TLC audit part cancelled before its rows were made": {
      rowProducts: { main_unit: [row("connect[console]", "connect")] },
      jobs: [...green("Change classification"), connectRow("failure"), { name: "Bounded TLC audits (${{ matrix.part }})", conclusion: "cancelled" }],
      failedLanes: ["Main unit tests"],
    },
  };
  const verdictsOf = (record) =>
    ["core", "meta", "connect"].map((product) => `${product} ${acceptance(record, product, { changedPaths: [] }).accepted}`).join(", ");
  const judged = (attempt) => {
    const evidence = recordEvidence({ ...attempt, planErrors: 0 });
    const lacking = evidence.jobs
      .filter((entry) => entry.conclusion === "not_run")
      .map((entry) => `${entry.name.replace(/^[A-Za-z ]+ \(/, "(")} ${entry.product}${entry.downstream ? " downstream" : ""}`);
    const verdicts = verdictsOf({ validation_result: "failure", plan: { mode: "workspace" }, product_evidence: evidence });
    return `${verdicts}; not run: ${lacking.join(", ") || "none"}`;
  };
  const refused = "core false, meta false, connect false";
  const coreAndMeta = "core true, meta true, connect false";
  const coreAlone = "core true, meta false, connect false";
  const expected = (verdicts, ...lacking) => `${verdicts}; not run: ${lacking.join(", ") || "none"}`;
  const mobRows = ["(mob 1/2) core", "(mob 2/2) core"];
  const restRows = ["(core+3) core", "(core+4) core"];
  const connectRows = ["(connect[host]) connect", "(connect[sdk]) connect"];
  // A record of another version than the judge's is no evidence: the two
  // versions hold different things under the same names.
  const versioned = (version) => verdictsOf(attestation({ jobs: connectRed, failedLanes: ["Main unit tests"], version }));
  assert.deepEqual(
    {
      ...Object.fromEntries(Object.entries(attempts).map(([label, attempt]) => [label, judged(attempt)])),
      "a record of version 1": versioned(1),
      "a record of version 2": versioned(2),
    },
    {
      "skipped with a Meta archive build at its cap": expected(refused, ...mobRows, "(meta-archive 1/2) meta", "(meta-archive 2/2) meta"),
      "skipped with a Meta archive build that failed": expected(refused, ...mobRows, "(meta-archive 1/2) meta", "(meta-archive 2/2) meta"),
      "skipped with a Connect archive build at its cap": expected(refused, ...mobRows, "(connect-archive 1/2) connect", "(connect-archive 2/2) connect"),
      "skipped with a Connect archive build that failed": expected(refused, ...mobRows, "(connect-archive 1/2) connect", "(connect-archive 2/2) connect"),
      "never created, Connect's row cancelled": expected(refused, ...restRows),
      "never created, Connect's row failed": expected(refused, ...restRows),
      "never created and listed cancelled": expected(refused, ...restRows),
      "never created, and no other row of the lane unsuccessful": expected(refused, ...restRows),
      "never created, with the archived lanes planned": expected(refused, ...restRows),
      "skipped with Core's own archive build at its cap": expected(refused, ...mobRows),
      "skipped with a Meta archive build at its cap, every wave holding rows": expected(
        refused,
        ...mobRows,
        "(meta-archive 1/2) meta",
        "(meta-archive 2/2) meta",
      ),
      "a Connect row cancelled, the other waves all without rows": expected(coreAndMeta),
      "a Connect row cancelled, every wave listed by its rows": expected(coreAndMeta),
      "never created, the wave's rows Connect's alone": expected(coreAndMeta, ...connectRows),
      "never created and listed cancelled, the wave's rows Connect's alone": expected(coreAndMeta, ...connectRows),
      "never created and listed as failed, the wave's rows Connect's alone": expected(coreAndMeta, ...connectRows),
      "never created and not listed, the wave's rows Connect's alone": expected(coreAndMeta, ...connectRows),
      "never created, a Meta row and a Connect row in the wave": expected(coreAlone, "(meta part 2 of 3) meta", "(connect[host]) connect"),
      "the archived run wave of a Meta package alone, skipped with its build": expected(coreAlone, "(meta-archive 1/2) meta", "(meta-archive 2/2) meta"),
      "never created and not listed": expected(refused, ...restRows),
      "a planned row missing from a wave that is listed": expected(refused, "(core+4) core"),
      "a Meta row missing from a wave that is listed": expected(coreAlone, "(meta part 2 of 3) meta"),
      "a name the plan has twice and the listing once": expected(refused, "(x) core"),
      "a downstream row the listing lacks": expected(refused, "(downstream meta) meta downstream"),
      "a TLC audit part cancelled before its rows were made": expected(refused),
      "a record of version 1": refused,
      "a record of version 2": coreAndMeta,
    },
  );

  // A row that did not run is named as one, by itself and under each lane
  // the gate flagged.
  const lacking = recordEvidence({ ...attempts["a planned row missing from a wave that is listed"], planErrors: 0 });
  assert.deepEqual(
    lacking.jobs.filter((entry) => entry.conclusion === "not_run"),
    [{ name: "Main unit tests (core+4)", conclusion: "not_run", product: "core", downstream: false }],
    "the record of a planned row the listing lacks",
  );
  const { reasons } = acceptance({ validation_result: "failure", plan: { mode: "workspace" }, product_evidence: lacking }, "core", { changedPaths: [] });
  assert.deepEqual(reasons, [
    "core depends on job Main unit tests (core+4) (not_run)",
    "lane Main unit tests (packed shards): core depends on job Main unit tests (core+4) (not_run)",
    "lane Main unit tests: core depends on job Main unit tests (core+4) (not_run)",
  ]);
  // A name that rows of different products render has no known product in a
  // row the listing lacks either, and refuses.
  const unknown = recordEvidence({
    rowProducts: { main_unit: [row("x", "core")], main_archive_run: [row("x", "connect")] },
    jobs: [...green("Change classification", "Main unit tests (x)"), connectRow("failure")],
    failedLanes: ["Main unit tests"],
    planErrors: 0,
  });
  assert.deepEqual(unknown.jobs.at(-1), { name: "Main unit tests (x)", conclusion: "not_run", product: null, downstream: false });
  assert.match(
    acceptance({ validation_result: "failure", plan: { mode: "workspace" }, product_evidence: unknown }, "core", { changedPaths: [] }).reasons.join("; "),
    /planned row Main unit tests \(x\) did not run and has no known product/,
  );
  // The unexpanded name of each planned lane's job names no row; any other
  // name, a placeholder row's among them, is a job.
  for (const spec of Object.values(LANE_JOBS)) {
    const listing = [{ name: "Change classification", conclusion: "success" }, { name: spec.name(placeholderRow), conclusion: "cancelled" }];
    const evidence = recordEvidence({ rowProducts: {}, jobs: listing, failedLanes: [], planErrors: 0 });
    const judgement = acceptance({ validation_result: "failure", plan: { mode: "workspace" }, product_evidence: evidence }, "core", { changedPaths: [] });
    assert.deepEqual(judgement.reasons, ["no failed lane recorded"], `${spec.name(placeholderRow)} names no row`);
  }
}

// The record step gives the record the plan's rows, and no count of them,
// and what the lane check said.
assert.ok(recordStep.includes("          ROW_PRODUCTS: ${{ needs.changes.outputs.row_products }}\n"), "the record reads the plan's rows");
assert.ok(!gateBlock.includes("WAVE_COUNTS"), "the record reads no count of a wave's rows");
assert.ok(recordStep.includes("          FAILED_LANES: ${{ steps.lanes.outputs.failed_lanes }}\n"), "the record reads the flagged lanes");
assert.ok(recordStep.includes("          PLAN_ERRORS: ${{ steps.lanes.outputs.plan_errors }}\n"), "the record reads the plan errors");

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
  // A call that failed after it had printed some of the jobs (the pages
  // before the error) is no listing: nothing of it is taken, as the answer
  // or as a part of the next call's.
  const partly = (stderr) => ({ status: 1, stdout: '{"name":"Rustdoc (core)","conclusion":"failure"}\n', stderr });
  assert.throws(
    () => listAttemptJobs({ repository: "o/r", runId: 42, attempt: 2, delays: [5], run: answers([partly("HTTP 404: Not Found")]), sleep: () => {} }),
    /HTTP 404/,
    "a call that failed is not the listing, whatever it printed",
  );
  assert.deepEqual(
    listAttemptJobs({ repository: "o/r", runId: 42, attempt: 2, delays: [5], run: answers([partly("HTTP 502"), ok]), sleep: () => {} }),
    listed,
    "what a failed call printed is not joined to the listing of the call after it",
  );
}

// --- The record command ----------------------------------------------------------

// The gate runs the record as a command. It takes the attempt's jobs from
// GitHub, or from a file where --jobs names one, and the plan's rows, the
// lanes the lane check flagged and its plan-level errors from three
// variables, and writes what recordEvidence makes of exactly those four.
// Here the plan has a Core row of the main unit lane that the listing lacks.
{
  const script = resolve(here, "ci-product-evidence.mjs");
  const scratch = mkdtempSync(join(tmpdir(), "product-evidence-"));
  try {
    const rowProducts = {
      clippy: [{ name: "core", product: "core" }, { name: "meta", product: "meta" }],
      main_unit: [{ name: "core 1/2", product: "core" }, { name: "core 2/2", product: "core" }],
    };
    const listed = [
      { name: "Clippy (core)", conclusion: "success" },
      { name: "Clippy (meta)", conclusion: "failure" },
      { name: "Main unit tests (core 1/2)", conclusion: "success" },
      { name: "Format + governance", conclusion: "success" },
      { name: GATE_JOB, conclusion: null },
    ];
    const jobsFile = join(scratch, "jobs.json");
    writeFileSync(jobsFile, JSON.stringify(listed));
    const output = join(scratch, "evidence.json");
    const record = (env, args = ["--output", output, "--jobs", jobsFile]) => {
      rmSync(output, { force: true });
      const result = spawnSync(process.execPath, [script, "record", ...args], {
        encoding: "utf8",
        env: { PATH: process.env.PATH, ...env },
      });
      return { result, evidence: existsSync(output) ? JSON.parse(readFileSync(output, "utf8")) : null };
    };
    const judged = (evidence, product) =>
      verdict({ validation_result: "failure", plan: { mode: "workspace" }, product_evidence: evidence }, product);
    const variables = { ROW_PRODUCTS: JSON.stringify(rowProducts), FAILED_LANES: '["Clippy"]', PLAN_ERRORS: "0" };

    const full = record(variables);
    assert.equal(full.result.status, 0, `the record command failed: ${full.result.stderr}`);
    assert.deepEqual(
      full.evidence,
      {
        version: EVIDENCE_VERSION,
        plan_errors: 0,
        failed_lanes: ["Clippy"],
        jobs: [
          job("Clippy (core)", "success", "core"),
          job("Clippy (meta)", "failure", "meta"),
          job("Main unit tests (core 1/2)", "success", "core"),
          job("Format + governance", "success", "core"),
          job("Main unit tests (core 2/2)", "not_run", "core"),
        ],
      },
      "the command records the file's jobs with the products of ROW_PRODUCTS, and the planned row the file lacks",
    );
    assert.equal(
      full.result.stdout,
      "recorded 4 jobs and 1 planned rows the listing lacks; 0 that ran or were planned have no known product\n",
    );
    assert.equal(judged(full.evidence, "core").accepted, false, "the Core row that did not run refuses Core");
    assert.match(judged(full.evidence, "core").reasons.join(" "), /Main unit tests \(core 2\/2\)/, "by its name");
    // The same listing with that row in it: only Meta's Clippy row is red.
    writeFileSync(jobsFile, JSON.stringify([...listed, { name: "Main unit tests (core 2/2)", conclusion: "success" }]));
    const whole = record(variables);
    assert.equal(judged(whole.evidence, "core").accepted, true, "with every Core row run, Meta's red row leaves Core accepted");
    assert.equal(judged(whole.evidence, "meta").accepted, false, "and refuses Meta");
    writeFileSync(jobsFile, JSON.stringify(listed));

    // Each variable is read. Without them nothing is made up: no row has a
    // product from a plan, no planned row is missed, and what the lane check
    // did not say stays unsaid, which clears no product.
    const bare = record({});
    assert.equal(bare.result.status, 0, `the record command failed without its variables: ${bare.result.stderr}`);
    assert.deepEqual(bare.evidence, recordEvidence({ rowProducts: {}, jobs: listed, failedLanes: null, planErrors: null }));
    assert.deepEqual([bare.evidence.failed_lanes, bare.evidence.plan_errors], [null, null]);
    assert.deepEqual(
      bare.evidence.jobs.map((entry) => [entry.name, entry.product]),
      [["Clippy (core)", null], ["Clippy (meta)", null], ["Main unit tests (core 1/2)", null], ["Format + governance", "core"]],
    );
    for (const product of ["core", "meta", "connect"]) {
      assert.equal(judged(bare.evidence, product).accepted, false, `a record without the gate's variables clears ${product}`);
    }
    assert.deepEqual(record({ ...variables, FAILED_LANES: "[]" }).evidence.failed_lanes, []);
    assert.equal(record({ ...variables, PLAN_ERRORS: "3" }).evidence.plan_errors, 3);
    assert.equal(record({ ...variables, PLAN_ERRORS: "" }).evidence.plan_errors, null, "an empty count is no count");

    // No output file named: usage, and nothing is listed or written.
    const unnamed = record(variables, ["--jobs", jobsFile]);
    assert.equal(unnamed.result.status, 2);
    assert.match(unnamed.result.stderr, /^usage: ci-product-evidence\.mjs record --output FILE \[--jobs FILE\]/);
    assert.equal(unnamed.evidence, null);

    // Without --jobs, as the gate runs it: the listing is GitHub's, asked
    // for with the run's own variables. A stand-in gh answers.
    const bin = join(scratch, "bin");
    mkdirSync(bin);
    const gh = join(bin, "gh");
    writeFileSync(gh, `#!/bin/sh\nprintf '%s\\n' "$@" > "${scratch}/gh-arguments"\ncat "${scratch}/gh-answer"\n`, { mode: 0o755 });
    writeFileSync(join(scratch, "gh-answer"), `${listed.map((entry) => JSON.stringify(entry)).join("\n")}\n`);
    const run = { ...variables, PATH: `${bin}:${process.env.PATH}`, GITHUB_REPOSITORY: "o/r", GITHUB_RUN_ID: "42", GITHUB_RUN_ATTEMPT: "3" };
    const asked = record(run, ["--output", output]);
    assert.equal(asked.result.status, 0, `the record command failed on GitHub's listing: ${asked.result.stderr}`);
    assert.deepEqual(asked.evidence, full.evidence, "GitHub's listing is recorded as the file's");
    assert.deepEqual(
      readFileSync(join(scratch, "gh-arguments"), "utf8").trim().split("\n"),
      ["api", "--paginate", "repos/o/r/actions/runs/42/attempts/3/jobs?per_page=30", "--jq", ".jobs[] | {name, conclusion}"],
    );
    // A listing that fails leaves no record, and the command says so by its status.
    writeFileSync(gh, "#!/bin/sh\necho 'gh: HTTP 404: Not Found' >&2\nexit 1\n");
    const unlisted = record(run, ["--output", output]);
    assert.notEqual(unlisted.result.status, 0, "a listing that fails fails the command");
    assert.equal(unlisted.evidence, null, "and writes no record");

    // A server error is retried once for each delay API_RETRY_DELAYS names,
    // and not at all without the variable: the gate names three. The stand-in
    // answers its first two calls with a server error, after one line of a
    // job as a call that failed midway through the pages leaves it, and its
    // third with the listing, and counts its calls.
    const tally = join(scratch, "gh-calls");
    writeFileSync(
      gh,
      `#!/bin/sh\ncount=$(cat "${tally}" 2>/dev/null || echo 0)\ncount=$((count + 1))\necho "$count" > "${tally}"\n` +
        `if [ "$count" -le 2 ]; then\n  echo '{"name":"Rustdoc (core)","conclusion":"failure"}'\n` +
        `  echo 'gh: HTTP 502: Bad Gateway' >&2\n  exit 1\nfi\ncat "${scratch}/gh-answer"\n`,
    );
    const called = () => Number(readFileSync(tally, "utf8"));
    const unretried = record(run, ["--output", output]);
    assert.notEqual(unretried.result.status, 0, "without API_RETRY_DELAYS a server error fails the command");
    assert.deepEqual([unretried.evidence, called()], [null, 1], "at its first call, with no record");
    rmSync(tally);
    const short = record({ ...run, API_RETRY_DELAYS: "0" }, ["--output", output]);
    assert.notEqual(short.result.status, 0, "one delay is one retry: the second server error fails the command");
    assert.deepEqual([short.evidence, called()], [null, 2]);
    rmSync(tally);
    const retried = record({ ...run, API_RETRY_DELAYS: "0 0" }, ["--output", output]);
    assert.equal(retried.result.status, 0, `the record command did not retry a server error twice: ${retried.result.stderr}`);
    assert.equal(called(), 3, "two delays are two retries");
    assert.deepEqual(retried.evidence, full.evidence, "and the listing of the third call is recorded");
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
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
