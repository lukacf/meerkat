#!/usr/bin/env node
// Contract test for scripts/ci-selftest-sections.mjs: a self-test's sections
// shared out over worker processes. A fixture script with numbered sections
// records which process ran what; the cases hold that every section runs
// once and in one process, that the parent runs none, that an unmarked block
// runs in every worker, and that the parent fails, each time by its own
// finding, when a section fails, a worker is killed, a worker leaves before
// the script's end, the processes disagree on the sections, or a section was
// never claimed.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { sectionRunFindings } from "./ci-selftest-sections.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const moduleUrl = pathToFileURL(resolve(here, "ci-selftest-sections.mjs")).href;
const scratch = mkdtempSync(join(tmpdir(), "ci-selftest-sections-selftest-"));

// The fixture: SECTIONS numbered sections, each recording the process that
// ran it. With BARRIER, section 0 does not end before another process has
// recorded section 1, so a passing run shows two processes at work.
const fixture = join(scratch, "fixture.mjs");
writeFileSync(
  fixture,
  `import { appendFileSync, existsSync } from "node:fs";
import { join } from "node:path";
import { sections } from ${JSON.stringify(moduleUrl)};
const record = (name) => appendFileSync(join(process.env.RECORD_DIR, name), \`\${process.pid}\\n\`);
const worker = process.env.CI_SELFTEST_SECTION_WORKER ?? "none";
record("outside");
const section = await sections(import.meta.url);
record("walked");
for (let number = 0; number < Number(process.env.SECTIONS); number += 1) {
  if (section()) {
    record(\`section-\${number}\`);
    if (process.env.FAIL_SECTION === String(number)) throw new Error(\`section \${number} fails\`);
    if (process.env.BARRIER === "1" && number === 0) {
      const waiter = new Int32Array(new SharedArrayBuffer(4));
      for (let waited = 0; waited < 300 && !existsSync(join(process.env.RECORD_DIR, "section-1")); waited += 1) Atomics.wait(waiter, 0, 0, 100);
    }
  }
}
{
  record("unmarked");
}
if (process.env.EXTRA_SECTION_IN_WORKER === worker) section();
if (process.env.LEAVE_EARLY_IN_WORKER === worker) process.exit(0);
if (process.env.KILLED_WORKER === worker) process.kill(process.pid, "SIGKILL");
section.done(process.env.DONE_PER_WORKER === "1" ? \`done in \${worker}\` : "fixture contracts hold");
`,
);

let caseNumber = 0;
function runFixture(env, script = fixture) {
  caseNumber += 1;
  const records = join(scratch, `records-${caseNumber}`);
  mkdirSync(records);
  const clean = { ...process.env };
  for (const name of Object.keys(clean)) if (name.startsWith("CI_SELFTEST_")) delete clean[name];
  const result = spawnSync("node", [script], { env: { ...clean, RECORD_DIR: records, ...env }, encoding: "utf8" });
  const ran = (name) => {
    try {
      return readFileSync(join(records, name), "utf8").split("\n").filter(Boolean);
    } catch {
      return [];
    }
  };
  return { ...result, ran, records, names: readdirSync(records).sort() };
}

try {
  // Shared out: every section once, each in one worker, none in the parent;
  // the code outside the sections in every process, an unmarked block in
  // every worker.
  {
    const run = runFixture({ CI_SELFTEST_JOBS: "3", SECTIONS: "40", BARRIER: "1" });
    assert.equal(run.status, 0, `a passing run ends with 0: ${run.stderr}`);
    assert.equal(run.stdout, "fixture contracts hold (40 sections in 3 processes)\n");
    assert.equal(run.stderr, "");
    const workers = new Set(run.ran("walked"));
    assert.equal(workers.size, 3, "three workers walked the script");
    assert.equal(run.ran("outside").length, 4, "the parent and each worker ran the code before the sections start");
    const [parent] = run.ran("outside").filter((pid) => !workers.has(pid));
    assert.ok(parent, "the parent is none of the workers");
    for (let number = 0; number < 40; number += 1) {
      const by = run.ran(`section-${number}`);
      assert.equal(by.length, 1, `section ${number} ran once`);
      assert.ok(workers.has(by[0]), `section ${number} ran in a worker, not in the parent`);
    }
    assert.notEqual(run.ran("section-0")[0], run.ran("section-1")[0], "a worker held in one section leaves the next to another");
    assert.deepEqual(new Set(run.ran("unmarked")), workers, "a block without the mark runs in every worker");
    assert.equal(run.ran("unmarked").length, 3);
  }

  // One process: every section in the script's own process, in order, and
  // the end line as the script gives it.
  {
    const run = runFixture({ CI_SELFTEST_JOBS: "1", SECTIONS: "5" });
    assert.equal(run.status, 0, run.stderr);
    assert.equal(run.stdout, "fixture contracts hold\n");
    const [only] = run.ran("outside");
    assert.equal(run.ran("outside").length, 1, "no worker starts");
    for (let number = 0; number < 5; number += 1) assert.deepEqual(run.ran(`section-${number}`), [only]);
    assert.deepEqual(run.names, ["outside", "section-0", "section-1", "section-2", "section-3", "section-4", "unmarked", "walked"]);
  }

  // A failing section fails the run with its error, and no section ran twice.
  {
    const run = runFixture({ CI_SELFTEST_JOBS: "3", SECTIONS: "12", FAIL_SECTION: "5" });
    assert.notEqual(run.status, 0, "a failed section fails the run");
    assert.match(run.stderr, /Error: section 5 fails/);
    assert.match(run.stderr, /ci-selftest-sections: worker [0-2] ended with status 1\n/);
    assert.match(run.stderr, /--- worker [0-2] ---\n/);
    assert.ok(!run.stdout.includes("fixture contracts hold"), "a failed run does not print the script's end line");
    for (let number = 0; number < 12; number += 1) assert.ok(run.ran(`section-${number}`).length <= 1, `section ${number} ran at most once`);
  }

  // A worker ended by a signal, and one that leaves with status 0 before the
  // script's end.
  {
    const killed = runFixture({ CI_SELFTEST_JOBS: "2", SECTIONS: "4", KILLED_WORKER: "1" });
    assert.notEqual(killed.status, 0);
    assert.match(killed.stderr, /ci-selftest-sections: worker 1 ended with signal SIGKILL\n/);
    const left = runFixture({ CI_SELFTEST_JOBS: "2", SECTIONS: "4", LEAVE_EARLY_IN_WORKER: "0" });
    assert.notEqual(left.status, 0);
    assert.match(left.stderr, /ci-selftest-sections: worker 0 ended with status 0 before the script's end \(it never reached section\.done\)\n/);
    assert.ok(!left.stdout.includes("fixture contracts hold"));
  }

  // Processes that disagree: on the number of sections, and on the end line.
  {
    const counted = runFixture({ CI_SELFTEST_JOBS: "2", SECTIONS: "4", EXTRA_SECTION_IN_WORKER: "1" });
    assert.notEqual(counted.status, 0);
    assert.match(counted.stderr, /ci-selftest-sections: worker 1 counted 5 sections and worker 0 counted 4: every process must make the same section\(\) calls\n/);
    const worded = runFixture({ CI_SELFTEST_JOBS: "2", SECTIONS: "4", DONE_PER_WORKER: "1" });
    assert.notEqual(worded.status, 0);
    assert.match(worded.stderr, /ci-selftest-sections: worker 1 ended with "done in 1" and worker 0 with "done in 0"\n/);
  }

  // A number of workers that is no positive integer is refused.
  for (const jobs of ["0", "two", "-1", "1.5"]) {
    const run = runFixture({ CI_SELFTEST_JOBS: jobs, SECTIONS: "2" });
    assert.notEqual(run.status, 0, `CI_SELFTEST_JOBS=${jobs} is refused`);
    assert.match(run.stderr, /CI_SELFTEST_JOBS must be a positive integer/);
    assert.deepEqual(run.ran("section-0"), [], "and no section runs");
  }

  // One level of workers: a sectioned script that a worker starts runs its
  // sections itself.
  {
    const outer = join(scratch, "outer.mjs");
    writeFileSync(
      outer,
      `import { spawnSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { sections } from ${JSON.stringify(moduleUrl)};
const section = await sections(import.meta.url);
if (section()) {
  const inner = spawnSync("node", [${JSON.stringify(fixture)}], { env: { ...process.env, SECTIONS: "3" }, encoding: "utf8" });
  writeFileSync(join(process.env.RECORD_DIR, "inner.json"), JSON.stringify({ status: inner.status, stdout: inner.stdout, stderr: inner.stderr }));
}
if (section()) {
  // A second section, so the outer script has something to share out.
}
section.done("outer contracts hold");
`,
    );
    const run = runFixture({ CI_SELFTEST_JOBS: "2" }, outer);
    assert.equal(run.status, 0, run.stderr);
    assert.equal(run.stdout, "outer contracts hold (2 sections in 2 processes)\n");
    const inner = JSON.parse(readFileSync(join(run.records, "inner.json"), "utf8"));
    assert.deepEqual(inner, { status: 0, stdout: "fixture contracts hold\n", stderr: "" }, "the inner script ran without workers");
    assert.equal(run.ran("outside").length, 1, "the inner script ran in one process");
    for (let number = 0; number < 3; number += 1) assert.deepEqual(run.ran(`section-${number}`), run.ran("outside"));
  }

  // The findings on a finished run's claim directory: a section no worker
  // claimed, and a claim no worker counted.
  {
    const claims = join(scratch, "claims");
    mkdirSync(claims);
    const runs = [0, 1].map((index) => ({ index, status: 0, signal: null, error: null, output: "" }));
    for (const index of [0, 1]) writeFileSync(join(claims, `worker-${index}.json`), JSON.stringify({ sections: 3, message: "held" }));
    for (const number of [0, 1, 2]) mkdirSync(join(claims, `section-${number}`));
    assert.deepEqual(sectionRunFindings(claims, runs), []);
    rmSync(join(claims, "section-1"), { recursive: true });
    assert.deepEqual(sectionRunFindings(claims, runs), ["section 1 of 3 was claimed by no worker"]);
    mkdirSync(join(claims, "section-1"));
    mkdirSync(join(claims, "section-7"));
    assert.deepEqual(sectionRunFindings(claims, runs), ["section-7 was claimed and no worker counted it"]);
  }
} finally {
  rmSync(scratch, { recursive: true, force: true });
}

console.log("ci-selftest-sections contracts hold");
