#!/usr/bin/env node
// The CI gate and the jobs it judges must agree. The gate's "Check lane
// results" shell (ci.yml, job gate) decides which lanes a plan requires, and
// each lane's job-level if: decides whether the lane runs. The two are
// written apart: pull request 1904 first required the WASM timer lane on a
// plan whose job condition skipped it, and the same change ran that lane on
// release projections, whose gate contract runs no wasm lane.
//
// For each plan below this selftest runs the planner as the changes job
// does. It evaluates every job's if: with GitHub's needs semantics (a job
// runs only when every job it needs succeeded, unless its condition calls a
// status function), gives each job that runs a success, and runs the gate's
// own shell on those results: the gate must pass. Then, for each job that
// ran, the gate must fail when that job fails, and when it is skipped
// instead (its dependents re-evaluated), unless ALLOWED_UNNOTICED names it
// with the reason.
//
// The workflow is read as text, like the other CI selftests. A job-level
// if: or needs: this reader cannot parse, an expression it does not model,
// or a changes output that is not the planner's fails the selftest. Comment
// and blank lines end no block, as in YAML.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "..");
const planner = resolve(here, "ci-cargo-lanes.mjs");

// The real v0.9.1 release bump and its first parent (see
// ci-release-projection-selftest.mjs): the release-projection plan.
const BUMP_PARENT = "1a4d341922da75ce7524f36b84b667494615e8ed";
const BUMP = "a954c519f592fdad7f47c5bcc7e40a23750e790a";

// A lane that ran and that the gate does not miss when it is skipped
// instead, keyed by event and job.
const ALLOWED_UNNOTICED = new Map([
  [
    "workflow_dispatch:main-unit-archive-build",
    "a dispatch's gate requires the post-merge lanes only on a push; the archived main-unit lanes only forbid failure there",
  ],
  [
    "workflow_dispatch:main-unit-archive-run",
    "a dispatch's gate requires the post-merge lanes only on a push; the archived main-unit lanes only forbid failure there",
  ],
]);

const SCENARIOS = [];
for (const event of ["pull_request", "push"]) {
  for (const [label, paths] of [
    ["docs only", ["docs/reference/build-and-ci.mdx"]],
    ["meerkat-core", ["crates/meerkat-core/src/lib.rs"]],
    ["the web runtime", ["crates/meerkat-web-runtime/src/lib.rs"]],
    ["the web runtime and a crate it builds on", ["crates/meerkat-web-runtime/src/lib.rs", "crates/meerkat-core/src/lib.rs"]],
    ["meerkat-cli", ["crates/meerkat-cli/src/main.rs"]],
    ["example 031", ["examples/031-wasm-mini-diplomacy-sh/web/package.json"]],
    ["the Web SDK", ["sdks/web/src/index.ts"]],
    ["the CI workflow", [".github/workflows/ci.yml"]],
    // Products (ci/products.json): their own rows, the published-floor job
    // and Connect's checks, and none of Core's push lanes.
    ["a Meta crate", ["meta/crates/meerkat-meta/src/lib.rs"]],
    ["a Connect crate", ["connect/crates/meerkat-connect/src/main.rs"]],
    ["Connect docs", ["connect/docs/site/index.mdx"]],
    ["Meta's Console", ["meta/console/src/main.tsx"]],
    ["meerkat-mob-mcp, which Meta builds on", ["crates/meerkat-mob-mcp/src/lib.rs"]],
  ]) {
    SCENARIOS.push([`${event}: ${label}`, event, ["--", ...paths]]);
  }
  SCENARIOS.push([
    `${event}: release projection`,
    event,
    ["--base", BUMP_PARENT, "--head", BUMP, "--reuse-release-evidence", `${BUMP_PARENT}:4242:2`],
  ]);
}
SCENARIOS.push(["workflow_dispatch: no base (whole workspace)", "workflow_dispatch", ["--base", "", "--head", "HEAD"]]);

// --- The workflow, read as text. ---

function readJobs(text) {
  const lines = text.split("\n");
  const start = lines.indexOf("jobs:");
  assert.ok(start >= 0, "ci.yml has a jobs: map");
  const jobs = [];
  let job = null;
  for (let index = start + 1; index < lines.length; index += 1) {
    const line = lines[index];
    if (/^\s*#/.test(line)) continue;
    if (/^\S/.test(line)) break;
    const header = line.match(/^ {2}([A-Za-z0-9_-]+):\s*$/);
    if (header) {
      job = { name: header[1], display: null, needs: [], if: null, outputs: null, line: index + 1 };
      jobs.push(job);
      continue;
    }
    if (!job) continue;
    // The job's display name (steps' names sit deeper).
    const display = line.match(/^ {4}name:\s*(.*\S)\s*$/);
    if (display) {
      job.display = display[1];
      continue;
    }
    const needs = line.match(/^ {4}needs:\s*(.*)$/);
    if (needs) {
      const value = needs[1].trim();
      if (value === "") {
        // A block list: every line deeper than the key is an item, a
        // comment or blank, so a comment between items does not end the
        // list and anything else fails.
        let next = index + 1;
        for (; next < lines.length; next += 1) {
          if (lines[next].trim() === "" || /^\s*#/.test(lines[next])) continue;
          if (lines[next].search(/\S/) <= 4) break;
          const item = lines[next].match(/^ {6}- ([A-Za-z0-9_-]+)\s*$/);
          assert.ok(item, `${job.name}: this selftest reads a needs: list of "- <job>" lines only, not ${lines[next].trim()} (line ${next + 1})`);
          job.needs.push(item[1]);
        }
        assert.ok(job.needs.length > 0, `${job.name}: needs: has no items (line ${index + 1})`);
        index = next - 1;
      } else if (value.startsWith("[")) {
        assert.match(value, /^\[[A-Za-z0-9_, -]*\]$/, `${job.name}: needs: ${value} (line ${index + 1})`);
        job.needs = value.slice(1, -1).split(",").map((name) => name.trim()).filter(Boolean);
      } else {
        assert.match(value, /^[A-Za-z0-9_-]+$/, `${job.name}: needs: ${value} (line ${index + 1})`);
        job.needs = [value];
      }
      continue;
    }
    const condition = line.match(/^ {4}if:\s*(.*)$/);
    if (condition) {
      const wrapped = condition[1].match(/^\$\{\{(.*)\}\}\s*$/);
      assert.ok(wrapped, `${job.name}: this selftest reads a one-line if: \${{ ... }} only (line ${index + 1})`);
      job.if = wrapped[1];
      continue;
    }
    if (/^ {4}outputs:\s*$/.test(line)) {
      // Read like a needs: list: comment and blank lines are skipped, and
      // every other line deeper than the key must be one of the planner's
      // outputs.
      job.outputs = new Map();
      let next = index + 1;
      for (; next < lines.length; next += 1) {
        if (lines[next].trim() === "" || /^\s*#/.test(lines[next])) continue;
        if (lines[next].search(/\S/) <= 4) break;
        const output = lines[next].match(/^ {6}([a-z0-9_]+): \$\{\{ steps\.plan\.outputs\.([a-z0-9_]+) \}\}\s*$/);
        assert.ok(output, `${job.name}: output ${lines[next].trim()} is not one of the planner's (line ${next + 1})`);
        job.outputs.set(output[1], output[2]);
      }
      index = next - 1;
    }
  }
  const names = new Set(jobs.map((one) => one.name));
  const seen = new Set();
  for (const one of jobs) {
    for (const need of one.needs) {
      assert.ok(names.has(need), `${one.name} needs ${need}, which is not a job`);
      assert.ok(seen.has(need), `${one.name} needs ${need}, which comes after it: this selftest evaluates jobs in file order`);
    }
    seen.add(one.name);
  }
  return jobs;
}

// The env map and the run block of the named step of the named job.
function readStep(text, jobName, stepName) {
  const lines = text.split("\n");
  const jobAt = lines.indexOf(`  ${jobName}:`);
  assert.ok(jobAt >= 0, `ci.yml has a job ${jobName}`);
  let at = -1;
  for (let index = jobAt + 1; index < lines.length; index += 1) {
    if (/^\s*#/.test(lines[index])) continue;
    if (/^ {0,2}\S/.test(lines[index])) break;
    if (lines[index].trim() === `- name: ${stepName}`) {
      at = index;
      break;
    }
  }
  assert.ok(at >= 0, `job ${jobName} has a step named ${stepName}`);
  const stepIndent = lines[at].indexOf("-");
  const env = {};
  let run = null;
  for (let index = at + 1; index < lines.length; index += 1) {
    if (/^\s*#/.test(lines[index])) continue;
    const indent = lines[index].search(/\S/);
    if (indent >= 0 && indent <= stepIndent) break;
    if (/^\s+env:\s*$/.test(lines[index])) {
      // Each value is read verbatim, so it must be one line: a block scalar
      // (KEY: >- or |) or a line deeper than the entries fails, where it
      // would otherwise render as its indicator.
      const envIndent = indent;
      let entryIndent = -1;
      for (index += 1; index < lines.length; index += 1) {
        const line = lines[index];
        if (line.trim() === "" || /^\s*#/.test(line)) continue;
        const lineIndent = line.search(/\S/);
        if (lineIndent <= envIndent) break;
        if (entryIndent < 0) entryIndent = lineIndent;
        assert.equal(lineIndent, entryIndent, `step ${stepName}: env line ${line.trim()} is not an entry: this selftest reads one-line values only (line ${index + 1})`);
        const entry = line.match(/^\s+([A-Z0-9_]+): (.*)$/);
        assert.ok(entry, `step ${stepName}: cannot read env entry ${line.trim()} (line ${index + 1})`);
        assert.ok(!/^[>|]/.test(entry[2]), `step ${stepName}: env ${entry[1]} is a block scalar: this selftest reads one-line values only (line ${index + 1})`);
        env[entry[1]] = entry[2];
      }
      index -= 1;
      continue;
    }
    if (/^\s+run: \|\s*$/.test(lines[index])) {
      const runIndent = indent;
      const body = [];
      for (index += 1; index < lines.length; index += 1) {
        const line = lines[index];
        if (line.trim() !== "" && line.search(/\S/) <= runIndent) break;
        body.push(line);
      }
      const bodyIndent = Math.min(...body.filter((line) => line.trim() !== "").map((line) => line.search(/\S/)));
      run = body.map((line) => line.slice(bodyIndent)).join("\n");
      break;
    }
  }
  assert.ok(run !== null && Object.keys(env).length > 0, `step ${stepName} has an env map and a run block`);
  return { env, run };
}

// --- GitHub expressions: the subset ci.yml's conditions use. ---

const TOKEN = /\s*(?:(\|\||&&|==|!=|!|\(|\)|,)|'((?:[^']|'')*)'|([A-Za-z_][A-Za-z0-9_.-]*)|(\d+))/y;

function tokenize(text) {
  const tokens = [];
  const source = text.trim();
  let position = 0;
  while (position < source.length) {
    TOKEN.lastIndex = position;
    const match = TOKEN.exec(source);
    assert.ok(match && match[0].length > 0, `cannot read ${JSON.stringify(source.slice(position))} in ${JSON.stringify(source)}`);
    if (match[1]) tokens.push(["op", match[1]]);
    else if (match[2] !== undefined) tokens.push(["str", match[2].replaceAll("''", "'")]);
    else if (match[3]) tokens.push(["id", match[3]]);
    else tokens.push(["num", Number(match[4])]);
    position = TOKEN.lastIndex;
  }
  return tokens;
}

function truthy(value) {
  return !(value === false || value === null || value === undefined || value === 0 || value === "");
}

function equal(left, right) {
  if (typeof left === "string" && typeof right === "string") return left.toLowerCase() === right.toLowerCase();
  assert.equal(typeof left, typeof right, `this selftest does not model comparing ${typeof left} with ${typeof right}`);
  return left === right;
}

function evaluate(expression, context) {
  const tokens = tokenize(expression);
  let at = 0;
  const isOp = (value) => tokens[at]?.[0] === "op" && tokens[at][1] === value;
  const expectOp = (value) => {
    assert.ok(isOp(value), `expected ${value} in ${expression}`);
    at += 1;
  };
  const primary = () => {
    const [kind, value] = tokens[at] ?? [];
    if (kind === "op" && value === "(") {
      at += 1;
      const inner = or();
      expectOp(")");
      return inner;
    }
    if (kind === "str" || kind === "num") {
      at += 1;
      return value;
    }
    if (kind === "id") {
      at += 1;
      if (isOp("(")) {
        at += 1;
        assert.ok(isOp(")"), `this selftest does not model ${value}() with arguments, in ${expression}`);
        at += 1;
        return context.call(value);
      }
      return context.lookup(value);
    }
    assert.fail(`unexpected ${kind} ${value} in ${expression}`);
  };
  const compare = () => {
    let left = primary();
    while (isOp("==") || isOp("!=")) {
      const op = tokens[at][1];
      at += 1;
      const right = primary();
      left = op === "==" ? equal(left, right) : !equal(left, right);
    }
    return left;
  };
  const not = () => {
    if (isOp("!")) {
      at += 1;
      return !truthy(not());
    }
    return compare();
  };
  const and = () => {
    let left = not();
    while (isOp("&&")) {
      at += 1;
      const right = not();
      left = truthy(left) ? right : left;
    }
    return left;
  };
  const or = () => {
    let left = and();
    while (isOp("||")) {
      at += 1;
      const right = and();
      left = truthy(left) ? left : right;
    }
    return left;
  };
  const value = or();
  assert.equal(at, tokens.length, `trailing tokens in ${expression}`);
  return value;
}

function render(text, context) {
  return text.replace(/\$\{\{(.*?)\}\}/g, (_, expression) => {
    const value = evaluate(expression, context);
    if (typeof value === "boolean") return value ? "true" : "false";
    return value === null || value === undefined ? "" : String(value);
  });
}

function contextFor(event, outputNames, outputs, results) {
  return {
    lookup(path) {
      if (path === "github.event_name") return event;
      if (path === "needs.changes.result") return results.get("changes") ?? "success";
      const output = path.match(/^needs\.changes\.outputs\.([a-z0-9_]+)$/);
      if (output) {
        assert.ok(outputNames.has(output[1]), `${path} is not an output of the changes job`);
        return outputs.get(outputNames.get(output[1])) ?? "";
      }
      const result = path.match(/^needs\.([A-Za-z0-9_-]+)\.result$/);
      if (result) {
        assert.ok(results.has(result[1]), `${path} is read before that job is decided`);
        return results.get(result[1]);
      }
      assert.fail(`this selftest does not model ${path}`);
    },
    call(name) {
      if (name === "cancelled") return false;
      if (name === "always") return true;
      assert.fail(`this selftest does not model ${name}()`);
    },
  };
}

// --- The planner, the jobs and the gate. ---

function planOutputs(event, args) {
  const result = spawnSync("node", [planner, "--format", "github", "--event", event, ...args], {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  assert.equal(result.status, 0, `the planner failed for ${event} ${args.join(" ")}: ${result.stderr}`);
  const outputs = new Map();
  const lines = result.stdout.split("\n");
  for (let index = 0; index < lines.length; index += 1) {
    const heredoc = lines[index].match(/^([a-z0-9_]+)<<(\S+)$/);
    if (heredoc) {
      const body = [];
      for (index += 1; index < lines.length && lines[index] !== heredoc[2]; index += 1) body.push(lines[index]);
      assert.ok(index < lines.length, `the planner's ${heredoc[1]} output is not closed`);
      outputs.set(heredoc[1], body.join("\n"));
      continue;
    }
    const pair = lines[index].match(/^([a-z0-9_]+)=(.*)$/);
    if (pair) outputs.set(pair[1], pair[2]);
  }
  return outputs;
}

function simulate(jobs, event, outputNames, outputs, forced = new Map()) {
  const results = new Map();
  for (const job of jobs) {
    if (job.name === "gate") continue;
    if (forced.has(job.name)) {
      results.set(job.name, forced.get(job.name));
      continue;
    }
    const context = contextFor(event, outputNames, outputs, results);
    const statusAware = job.if !== null && /\b(always|cancelled|failure|success)\s*\(/.test(job.if);
    const needsMet = job.needs.every((need) => results.get(need) === "success");
    const runs = statusAware
      ? truthy(evaluate(job.if, context))
      : needsMet && (job.if === null || truthy(evaluate(job.if, context)));
    results.set(job.name, runs ? "success" : "skipped");
  }
  return results;
}

function runGate(step, event, outputNames, outputs, results) {
  const context = contextFor(event, outputNames, outputs, results);
  const env = { PATH: process.env.PATH, HOME: process.env.HOME ?? "/tmp" };
  for (const [key, value] of Object.entries(step.env)) env[key] = render(value, context);
  const run = spawnSync("bash", ["-c", step.run], { env, encoding: "utf8" });
  return { status: run.status, errors: run.stdout.split("\n").filter((line) => line.startsWith("::error::")) };
}

// The release-projection plan needs the real bump; CI checks out depth 2.
function hasCommit(sha) {
  return spawnSync("git", ["cat-file", "-e", `${sha}^{commit}`], { cwd: root }).status === 0;
}
if (!hasCommit(BUMP) || !hasCommit(BUMP_PARENT)) {
  const fetched = spawnSync("git", ["fetch", "--no-tags", "--depth=2", "origin", BUMP], { cwd: root, stdio: "inherit" });
  assert.equal(fetched.status, 0, `could not fetch the v0.9.1 bump ${BUMP} from origin`);
}

// The reader and the evaluator on known inputs.
assert.equal(evaluate("github.event_name == 'PUSH' && !cancelled()", contextFor("push", new Map(), new Map(), new Map())), true);
assert.equal(evaluate("'a' == 'b' || 'c'", contextFor("push", new Map(), new Map(), new Map())), "c");
assert.throws(() => evaluate("github.ref == 'x'", contextFor("push", new Map(), new Map(), new Map())), /does not model github\.ref/);
assert.throws(() => evaluate("contains('a', 'b')", contextFor("push", new Map(), new Map(), new Map())), /does not model contains/);
// A comment between needs: items does not end the list; any other line in
// it, or a list with no item, fails.
const knownJobs = (needs) => `jobs:\n  a:\n    runs-on: x\n  b:\n    runs-on: x\n  c:\n    needs:\n${needs}    runs-on: x\n`;
assert.deepEqual(readJobs(knownJobs("      - a\n      # b is read too\n\n      - b\n"))[2].needs, ["a", "b"]);
assert.throws(() => readJobs(knownJobs("      - a\n      b: x\n")), /reads a needs: list of "- <job>" lines only/);
assert.throws(() => readJobs(knownJobs("    - a\n")), /needs: has no items/);
// An env value is one line: a block scalar, a deeper line or an entry this
// reader cannot read fails.
const knownStep = (env) => `jobs:\n  gate:\n    steps:\n      - name: Check\n        env:\n${env}        run: |\n          true\n`;
assert.deepEqual(readStep(knownStep("          A: ${{ x }}\n          # a comment\n          B: two\n"), "gate", "Check").env, { A: "${{ x }}", B: "two" });
assert.throws(() => readStep(knownStep("          A: >-\n            folded\n"), "gate", "Check"), /env A is a block scalar/);
assert.throws(() => readStep(knownStep("          A: |\n          B: two\n"), "gate", "Check"), /env A is a block scalar/);
assert.throws(() => readStep(knownStep("          A: one\n            two\n"), "gate", "Check"), /env line two is not an entry/);
assert.throws(() => readStep(knownStep("          A: one\n          lower: two\n"), "gate", "Check"), /cannot read env entry lower: two/);
// A comment or blank line ends no block: not the jobs: map (a column-0
// comment), a job, its outputs:, its steps or a step.
const knownMap = [
  "jobs:",
  "  changes:",
  "    outputs:",
  "      a: ${{ steps.plan.outputs.a }}",
  "",
  "    # b is the planner's too",
  "      b: ${{ steps.plan.outputs.b }}",
  "    runs-on: x",
  "# the gate",
  "  gate:",
  "  # its steps",
  "    needs: [changes]",
  "    steps:",
  "      - name: Check",
  "      # its env",
  "        env:",
  "          A: one",
  "        run: |",
  "          true",
  "",
].join("\n");
assert.deepEqual(
  readJobs(knownMap).map((job) => [job.name, job.needs, [...(job.outputs ?? [])]]),
  [["changes", [], [["a", "a"], ["b", "b"]]], ["gate", ["changes"], []]],
);
assert.deepEqual(readStep(knownMap, "gate", "Check").env, { A: "one" });
assert.throws(() => readJobs("jobs:\n  changes:\n    outputs:\n      a: ${{ steps.other.outputs.a }}\n"), /output a: \$\{\{ steps\.other\.outputs\.a \}\} is not one of the planner's/);

const workflow = readFileSync(resolve(root, ".github/workflows/ci.yml"), "utf8");
const jobs = readJobs(workflow);
const changes = jobs.find((job) => job.name === "changes");
assert.ok(changes?.outputs?.size > 0, "the changes job declares the planner's outputs");
const gateJob = jobs.find((job) => job.name === "gate");
assert.ok(gateJob, "ci.yml has a gate job");
assert.deepEqual(
  jobs.filter((job) => job.name !== "gate" && !gateJob.needs.includes(job.name)).map((job) => job.name),
  [],
  "the gate needs every other job, so it sees each result",
);
// The gate's budget step measures a job that waits for no plan from the
// job's own start, and every other job behind the change classification:
// it adds the classification's seconds, and its runner queue, to the path
// of each job ROOT_JOB_NAMES does not name. The list goes by display name,
// and nothing else binds it to the jobs. A job that needs no other job and
// is absent from it is charged for a classification it never waited for; a
// name it keeps for a job that does wait hides that wait. So the list is
// exactly the display names of the jobs that need no other job.
{
  const budget = readStep(workflow, "gate", "Enforce lane execution budget");
  assert.equal(typeof budget.env.ROOT_JOB_NAMES, "string", "the gate's budget step names the jobs that wait for no plan (ROOT_JOB_NAMES)");
  const listed = budget.env.ROOT_JOB_NAMES.split(",");
  const roots = jobs.filter((job) => job.needs.length === 0);
  for (const job of roots) {
    assert.ok(job.display, `${job.name} needs no other job, so the budget step must find it by a display name, and it has none`);
  }
  assert.equal(new Set(listed).size, listed.length, `ROOT_JOB_NAMES names a job twice: ${listed.join(", ")}`);
  assert.deepEqual(
    [...listed].sort(),
    roots.map((job) => job.display).sort(),
    "ROOT_JOB_NAMES is exactly the display names of the jobs that need no other job",
  );
}
const gate = readStep(workflow, "gate", "Check lane results");

// The gate sees one result for a matrix job. Check what produces that
// result too: evaluating the job's if alone cannot detect a missing leg.
const ratchets = jobs.find((job) => job.name === "ratchets");
assert.deepEqual(ratchets.needs, ["changes", "stagger"]);
assert.equal(ratchets.if, null);
const ratchetText = workflow.split("\n  ratchets:\n")[1].split(/\n  [\w-]+:\n/)[0];
const matrix = ratchetText.match(/^    strategy:\n      fail-fast: false\n      matrix:\n        part: \$\{\{ fromJSON\((.+)\) \}\}\n    env:$/m);
assert.ok(matrix, "ratchets has one part axis and does not cancel a sibling on failure");
assert.doesNotMatch(ratchetText, /^\s*continue-on-error:/m);
const contracts = [
  "verify-schema-freshness", "verify-sdk-codegen-freshness", "verify-sdk-event-inventory",
  "verify-rpc-surface-alignment", "verify-rest-surface-alignment", "verify-sdk-wrapper-freshness",
];
const drift = ["machine-check-drift", "protocol-check-drift"];
const audits = ["runtime-authority-bypass", "wrapper-forwarding-gate"];
const posters = "verify-machine-poster-coverage";
const diagnostics = new Map([
  [contracts[0], "fresh-contract-schemas"],
  [drift[0], "fresh-machine-artifacts"],
  [drift[1], "fresh-protocol-artifacts"],
]);
// Read every list item, not just the ones beginning with `- name:`. Refuse
// an unfamiliar form instead of counting only the first make in a block.
function ratchetSteps(text) {
  const [header, ...items] = text.split(/^      -(?: |$)/m);
  assert.match(header.trimEnd(), /\n    steps:$/);
  return items.map((item) => {
    const lines = item.split("\n").filter((line) => line.trim() && !/^\s*#/.test(line));
    assert.match(lines[0], /^name: \S/, "ratchet step must start with a name");
    const name = lines[0].slice(6);
    const condition = item.match(/^        if: \$\{\{ (.+) \}\}$/m)?.[1];
    assert.equal(item.match(/^        if:/gm)?.length ?? 0, Number(condition !== undefined), `${name}: unreadable or repeated condition`);
    const id = item.match(/^        id: (\w+)$/m)?.[1];
    const artifact = item.match(/^          name: (fresh-[\w-]+)$/m)?.[1];
    const actions = lines.filter((line) => /^        (?:run|uses):/.test(line));
    assert.equal(actions.length, 1, `${name}: exactly one run or uses`);
    const [action] = actions;
    if (artifact) assert.match(action, /^        uses: actions\/upload-artifact@/);
    let command;
    if (action.startsWith("        run:")) {
      const at = lines.indexOf(action);
      const keyIndent = action.search(/\S/);
      let end = at + 1;
      while (end < lines.length && lines[end].search(/\S/) > keyIndent) end++;
      const block = lines.slice(at + 1, end).map((line) => line.replace(/^ {10}/, ""));
      if (name === "Report selected ratchets") {
        assert.equal(action, "        run: |");
        assert.deepEqual(block, [
          'echo "generated contract paths changed: ${GENERATED_CONTRACT}"',
          'echo "machine authority paths changed: ${MACHINE_AUTHORITY}"',
          'echo "machine poster inputs changed: ${MACHINE_POSTERS}"',
        ]);
      } else if (id === "machine_drift" || id === "protocol_drift") {
        const kind = id.split("_")[0];
        command = `${kind}-check-drift`;
        assert.equal(action, "        run: |");
        assert.deepEqual(block, [`if make ${command}; then`, "  exit 0", "fi", `make ${kind}-codegen`, "exit 1"], name);
      } else {
        command = action.match(/^        run: make ([\w-]+)$/)?.[1];
        assert.ok(command && !block.length, `${name}: expected one make command`);
      }
    }
    if (!command && !artifact) assert.equal(condition, undefined, `${name}: setup runs in every leg`);
    return { condition, command, artifact, id };
  });
}
const steps = ratchetSteps(ratchetText);
assert.deepEqual(steps.flatMap((s) => s.command ? [s.command] : []), [...contracts, ...drift, posters, ...audits], "the complete ratchet command inventory");
assert.deepEqual(steps.filter((s) => s.artifact).map((s) => s.artifact), [...diagnostics.values()]);
const ordinary = "        run: make verify-sdk-event-inventory";
assert.throws(
  () => ratchetSteps(ratchetText.replace(ordinary, "        run: |\n          make verify-sdk-event-inventory\n          make verify-sdk-event-inventory")),
  /expected one make command/,
);
assert.throws(
  () => ratchetSteps(ratchetText.replace(ordinary, `${ordinary}\n${" ".repeat(9)}&& make verify-sdk-event-inventory`)),
  /expected one make command/,
);
assert.throws(() => ratchetSteps(ratchetText.replace(ordinary, `${ordinary}\n      - run: make verify-sdk-event-inventory`)), /must start with a name/);
const flags = ["generated_contract", "machine_authority", "machine_posters", "rust_changed", "governance_gates"];
function ratchetLegs(event, outputs, failures = []) {
  const context = contextFor(event, changes.outputs, outputs, new Map());
  const parts = JSON.parse(evaluate(matrix[1], context));
  return parts.map((part) => {
    const checks = [];
    const uploads = [];
    const outcomes = new Map();
    let failed = failures.includes(`setup:${part}`);
    const leg = {
      lookup(key) {
        if (key === "matrix.part") return part;
        if (outcomes.has(key)) return outcomes.get(key);
        return context.lookup(key);
      },
      call: (key) => key === "failure" ? failed : context.call(key),
    };
    for (const { command, condition, artifact, id } of steps) {
      // Without a status function, Actions implicitly requires success().
      const runs = (!failed || condition?.includes("failure()")) && (!condition || truthy(evaluate(condition, leg)));
      if (runs && command) {
        checks.push(command);
        if (failures.includes(command)) failed = true;
      }
      if (id) outcomes.set(`steps.${id}.outcome`, !runs ? "skipped" : failed ? "failure" : "success");
      if (runs && artifact) uploads.push(artifact);
    }
    return { part, display: render(ratchets.display, leg), checks, uploads, failed };
  });
}
for (const event of ["pull_request", "push", "workflow_dispatch"]) {
  for (let bits = 0; bits < 2 ** flags.length; bits++) {
    const outputs = new Map(flags.map((flag, i) => [flag, String(Boolean(bits & (1 << i)))]));
    const [generated, machine, poster, rust, governance] = flags.map((key) => outputs.get(key) === "true");
    const split = event === "pull_request" && generated && machine;
    const legs = ratchetLegs(event, outputs);
    const label = `ratchets ${event} ${bits}`;
    assert.deepEqual(legs.map((row) => row.part), split ? ["contracts", "drift"] : ["all"], label);
    for (const { part, display, checks, uploads } of legs) {
      assert.equal(display, part === "all" ? "Generation ratchets" : `Generation ratchets (${part})`, label);
      const expected = [
        ...(generated ? contracts : []), ...(machine ? drift : []), ...(machine || poster ? [posters] : []),
        ...(rust || governance ? audits : []),
      ].filter((command) => !split || (drift.includes(command) === (part === "drift")));
      assert.deepEqual(checks, expected, `${label} ${part}: every selected check, once and in order`);
      assert.deepEqual(uploads, [], `${label}: no diagnostic on success`);
    }
  }
}

// Exercise both single-leg failures through the actual gate shell. The
// matrix has no soft failures and its job result covers all of its legs.
{
  const event = "pull_request";
  const outputs = planOutputs(event, ["--candidate-only", "--", "artifacts/schemas/version.json", "crates/meerkat-machine-schema/src/lib.rs"]);
  const results = simulate(jobs, event, changes.outputs, outputs);
  const legs = ratchetLegs(event, outputs);
  assert.equal(legs.length, 2);
  assert.equal(runGate(gate, event, changes.outputs, outputs, results).status, 0);
  for (const { part, checks } of legs) {
    for (const command of checks) {
      const rows = ratchetLegs(event, outputs, [command]);
      assert.deepEqual(rows.filter((row) => row.failed).map((row) => row.part), [part], command);
      assert.deepEqual(rows.flatMap((row) => row.uploads), diagnostics.has(command) ? [diagnostics.get(command)] : [], command);
      const sibling = rows.find((row) => row.part !== part);
      assert.deepEqual(sibling, legs.find((row) => row.part !== part), `${command}: the sibling still runs`);
      const failed = new Map(results).set("ratchets", rows.some((row) => row.failed) ? "failure" : "success");
      const verdict = runGate(gate, event, changes.outputs, outputs, failed);
      assert.equal(verdict.status, 1, `${command}: a failed leg fails the gate`);
      assert.ok(verdict.errors.some((error) => error.includes("Generation ratchets")), command);
    }
  }
  // A setup failure on the drift runner must not compete for the schema
  // artifact. Independent failures must retain both sets of diagnostics.
  const setup = ratchetLegs(event, outputs, ["setup:drift"]);
  assert.deepEqual(setup.flatMap((row) => row.uploads), []);
  for (const check of drift) {
    const both = ratchetLegs(event, outputs, [contracts[0], check]);
    assert.deepEqual(both.map((row) => row.failed), [true, true]);
    assert.deepEqual(both.flatMap((row) => row.uploads), [diagnostics.get(contracts[0]), diagnostics.get(check)]);
  }
}

const unnoticedUsed = new Set();
for (const [label, event, args] of SCENARIOS) {
  const outputs = planOutputs(event, args);
  const results = simulate(jobs, event, changes.outputs, outputs);
  const consistent = runGate(gate, event, changes.outputs, outputs, results);
  assert.equal(
    consistent.status,
    0,
    `${label}: the gate refuses a run in which every lane the plan selected ran and passed: ${consistent.errors.join(" ")}`,
  );
  for (const [name, result] of results) {
    if (name === "changes" || result !== "success") continue;
    const failed = new Map(results);
    failed.set(name, "failure");
    assert.notEqual(runGate(gate, event, changes.outputs, outputs, failed).status, 0, `${label}: the gate passes a failed ${name}`);
    const skipped = simulate(jobs, event, changes.outputs, outputs, new Map([[name, "skipped"]]));
    if (runGate(gate, event, changes.outputs, outputs, skipped).status === 0) {
      const key = `${event}:${name}`;
      assert.ok(ALLOWED_UNNOTICED.has(key), `${label}: the gate passes a run in which ${name} did not run although its condition selected it`);
      unnoticedUsed.add(key);
    }
  }
}
for (const key of ALLOWED_UNNOTICED.keys()) {
  assert.ok(unnoticedUsed.has(key), `ALLOWED_UNNOTICED names ${key}, which the gate now notices: remove it`);
}
console.log(`CI gate agrees with the job conditions in ${SCENARIOS.length} plans`);
