// Sections of a self-test, shared out over several processes of the same
// script.
//
// A self-test that is a list of independent top-level blocks, each running
// its own child processes one after another, used one of the runner's CPUs
// for as long as the list is. Such a script marks each block as a section:
//
//   import { sections } from "./ci-selftest-sections.mjs";
//   const section = await sections(import.meta.url);
//
//   if (section()) {
//     ... one block ...
//   }
//   if (section()) {
//     ... the next ...
//   }
//   section.done("the contracts hold");
//
// Run plainly, the script is the parent: `sections` starts worker processes
// of the same script and ends the process with their verdict, so the parent
// runs no block itself. Every worker walks the whole script; `section()`
// numbers its calls in order and is true in exactly one worker, the first
// to claim that number (a directory made in the run's claim directory, which
// only one process can make). A worker that is busy in a long block claims
// nothing meanwhile, so the others take the blocks after it: the list is
// shared out as it is worked off, with no table of weights to keep.
//
// The parent passes only when
//   - every worker ended with status 0 (a failed assertion ends its worker
//     with the error, as it ended the script before),
//   - every worker reached `section.done` and counted the same number of
//     `section()` calls, and
//   - every one of those numbers was claimed.
// Together: each section ran once, to its end, in one worker. A block that
// is not marked runs in every worker, so forgetting the mark costs time and
// drops nothing. Code outside the blocks (the helpers, the constants) runs
// in every worker.
//
// What a script must hold to for this to be true: the same `section()` calls
// in the same order in every process (top level only: not under a condition
// that differs between processes, not inside another section), and blocks
// that do not read what another block left behind.
//
// CI_SELFTEST_JOBS sets the number of workers (default: the available CPUs,
// at most 4). With 1 there are no workers: the script runs every section
// itself, in order, as a script without sections does. So does a script
// that another script's worker starts: one level of workers is enough.

import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { availableParallelism, tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

// A worker's environment: the script it is a worker of, the run's claim
// directory and its own number.
const SCRIPT_ENV = "CI_SELFTEST_SECTION_SCRIPT";
const CLAIMS_ENV = "CI_SELFTEST_SECTION_CLAIMS";
const WORKER_ENV = "CI_SELFTEST_SECTION_WORKER";
const JOBS_ENV = "CI_SELFTEST_JOBS";
const DEFAULT_MAX_JOBS = 4;

function requestedJobs() {
  const raw = process.env[JOBS_ENV];
  if (raw === undefined || raw === "") return Math.max(1, Math.min(DEFAULT_MAX_JOBS, availableParallelism()));
  if (!/^[1-9][0-9]*$/.test(raw)) throw new Error(`${JOBS_ENV} must be a positive integer, not ${JSON.stringify(raw)}`);
  return Number(raw);
}

// Every section, in this process: no workers.
function inProcess() {
  const section = () => true;
  section.done = (message) => {
    console.log(message);
  };
  return section;
}

// A worker: a section is this process's when it claims the section's number.
function worker(claims, index) {
  let count = 0;
  const section = () => {
    const number = count;
    count += 1;
    try {
      mkdirSync(join(claims, `section-${number}`));
    } catch (error) {
      if (error.code === "EEXIST") return false;
      throw error;
    }
    return true;
  };
  section.done = (message) => {
    const report = join(claims, `worker-${index}.json`);
    writeFileSync(`${report}.tmp`, JSON.stringify({ sections: count, message }));
    renameSync(`${report}.tmp`, report);
  };
  return section;
}

function runWorker(script, claims, index) {
  return new Promise((resolveRun) => {
    const child = spawn(process.execPath, [...process.execArgv, script, ...process.argv.slice(2)], {
      env: { ...process.env, [SCRIPT_ENV]: script, [CLAIMS_ENV]: claims, [WORKER_ENV]: String(index) },
      stdio: ["ignore", "pipe", "pipe"],
    });
    const output = [];
    child.stdout.on("data", (chunk) => output.push(chunk));
    child.stderr.on("data", (chunk) => output.push(chunk));
    const ended = (status, signal, error) =>
      resolveRun({ index, status, signal, error, output: Buffer.concat(output).toString("utf8") });
    child.on("error", (error) => ended(null, null, error));
    child.on("close", (status, signal) => ended(status, signal, null));
  });
}

// What is wrong with a finished run, one line per finding; none when each
// section ran once, to its end. `runs` holds each worker's number, exit
// status, signal and start error; `claims` is the run's claim directory.
export function sectionRunFindings(claims, runs) {
  const problems = [];
  for (const run of runs) {
    if (run.error) problems.push(`worker ${run.index} did not start: ${run.error.message}`);
    else if (run.status !== 0) problems.push(`worker ${run.index} ended with ${run.signal ? `signal ${run.signal}` : `status ${run.status}`}`);
  }
  if (problems.length > 0) return problems;
  const reports = [];
  for (const run of runs) {
    const path = join(claims, `worker-${run.index}.json`);
    if (!existsSync(path)) {
      problems.push(`worker ${run.index} ended with status 0 before the script's end (it never reached section.done)`);
      continue;
    }
    reports.push({ index: run.index, ...JSON.parse(readFileSync(path, "utf8")) });
  }
  if (problems.length > 0) return problems;
  const [first] = reports;
  for (const report of reports) {
    if (report.sections !== first.sections) {
      problems.push(
        `worker ${report.index} counted ${report.sections} sections and worker ${first.index} counted ${first.sections}: every process must make the same section() calls`,
      );
    }
    if (report.message !== first.message) {
      problems.push(`worker ${report.index} ended with ${JSON.stringify(report.message)} and worker ${first.index} with ${JSON.stringify(first.message)}`);
    }
  }
  if (problems.length > 0) return problems;
  const claimed = new Set(readdirSync(claims).filter((name) => name.startsWith("section-")));
  for (let number = 0; number < first.sections; number += 1) {
    if (!claimed.delete(`section-${number}`)) problems.push(`section ${number} of ${first.sections} was claimed by no worker`);
  }
  for (const name of [...claimed].sort()) problems.push(`${name} was claimed and no worker counted it`);
  return problems;
}

// Written before the process ends: a pipe takes a long text in pieces.
function written(stream, text) {
  return text === "" ? Promise.resolve() : new Promise((flushed) => stream.write(text, () => flushed()));
}

// See the head of this file. `scriptUrl` is the calling script's
// import.meta.url.
export async function sections(scriptUrl) {
  const script = fileURLToPath(scriptUrl);
  if (process.env[SCRIPT_ENV] !== undefined && process.env[SCRIPT_ENV] !== "") {
    // Inside a worker's process tree: this script's own worker, or a script
    // some worker started, which runs its sections itself.
    if (process.env[SCRIPT_ENV] !== script) return inProcess();
    const claims = process.env[CLAIMS_ENV] ?? "";
    const index = process.env[WORKER_ENV] ?? "";
    if (claims === "" || !/^[0-9]+$/.test(index)) throw new Error(`${CLAIMS_ENV} and ${WORKER_ENV} must be set with ${SCRIPT_ENV}`);
    return worker(claims, Number(index));
  }
  const jobs = requestedJobs();
  if (jobs === 1) return inProcess();

  const claims = mkdtempSync(join(tmpdir(), "ci-selftest-sections-"));
  let out = "";
  let err = "";
  let status = 1;
  try {
    const runs = await Promise.all(Array.from({ length: jobs }, (_, index) => runWorker(script, claims, index)));
    const problems = sectionRunFindings(claims, runs);
    const failed = problems.length > 0;
    for (const run of runs) {
      if (run.output === "") continue;
      // A passing run's workers are quiet; whatever one printed is shown,
      // under its number when the run failed.
      if (failed) err += `--- worker ${run.index} ---\n${run.output}${run.output.endsWith("\n") ? "" : "\n"}`;
      else out += run.output;
    }
    if (failed) {
      for (const problem of problems) err += `ci-selftest-sections: ${problem}\n`;
    } else {
      const report = JSON.parse(readFileSync(join(claims, "worker-0.json"), "utf8"));
      out += `${report.message} (${report.sections} sections in ${jobs} processes)\n`;
      status = 0;
    }
  } finally {
    rmSync(claims, { recursive: true, force: true });
  }
  await written(process.stdout, out);
  await written(process.stderr, err);
  process.exit(status);
}
