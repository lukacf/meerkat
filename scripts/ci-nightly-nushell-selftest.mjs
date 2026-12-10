#!/usr/bin/env node
// Contracts of the nightly workflow's Nushell job, of the pin it reads and of
// the two scripts it runs.
//
// The shell tool's default program is Nushell, and its real-shell rows are
// ignored rows behind the feature integration-real-tests. The job
// nushell-rows fetches the ONE Nushell release the tree pins
// (ci/nushell-pin.json, through scripts/fetch-pinned-nushell.py), puts it in
// front of PATH for the rows alone and runs them with MEERKAT_REQUIRE_NUSHELL=1,
// under which a row that needs Nushell and finds no `nu` fails
// (scripts/ci-nightly-nushell-rows.sh). It stands in nightly.yml, before the
// independent exclusivity checks, and in no push or pull-request workflow: no gate
// reads its result.
//
// This file runs as the first step of that job and in no push or
// pull-request lane (the Makefile's lane self-test target does not name it).
// It needs no network and no Nushell: the fetch script is run against a
// fixture archive on disk, the rows script against stand-ins for the fetch
// script and for Cargo. Run it by hand after a change of the job, the pin or
// either script: node scripts/ci-nightly-nushell-selftest.mjs
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");
const SELF = "scripts/ci-nightly-nushell-selftest.mjs";
const FETCH = "scripts/fetch-pinned-nushell.py";
const ROWS = "scripts/ci-nightly-nushell-rows.sh";
const PIN = "ci/nushell-pin.json";
const JOB = "nushell-rows";
const NAME = "Real-shell rows of the shell tool";
const CONTRACTS = "Contracts of the nightly Nushell job";
const STEP = "Real-shell rows against the pinned Nushell";
const COMMAND = `bash ${ROWS} "\${RUNNER_TEMP}/pinned-nushell"`;
const VARIABLE = "MEERKAT_REQUIRE_NUSHELL";
const CONDITION = "    if: ${{ !cancelled() && !inputs.graph_only }}";
const JOB_TOOLS = ["job_cancel_tool", "job_status_tool", "jobs_list_tool"];
const JOBS_TARGET = "integration_shell_jobs";
const FILTER =
  `test(/^builtin::shell::(tool|${JOB_TOOLS.join("|")})::tests::integration_real_/) | ` +
  "test(/^builtin::composite::shell_beside_file_tools_tests::a_nushell_launch_/) | " +
  `(binary(${JOBS_TARGET}) & test(/^integration_real_/))`;
const TARGETS = `-p meerkat-tools --lib --test ${JOBS_TARGET} --features integration-real-tests`;
const SHELL = "crates/meerkat-tools/src/builtin/shell";
const TOOL = `${SHELL}/tool.rs`;
const JOB_FIXTURE = `${SHELL}/real_shell_job_fixture.rs`;
const JOBS_TARGET_FILE = `crates/meerkat-tools/tests/${JOBS_TARGET}.rs`;
const COMPOSITE = "crates/meerkat-tools/src/builtin/composite/shell_beside_file_tools_tests.rs";

for (const path of [PIN, FETCH, ROWS]) assert.ok(existsSync(resolve(root, path)), `the tree has ${path}`);
const nightly = read(".github/workflows/nightly.yml");
const nightlyLines = nightly.split("\n");

function jobLines(job) {
  const start = nightlyLines.indexOf(`  ${job}:`);
  assert.ok(start >= 0, `nightly.yml has the job ${job}`);
  const next = nightlyLines.findIndex((line, index) => index > start && /^  [A-Za-z0-9_-]+:\s*$/.test(line));
  const lines = nightlyLines.slice(start, next === -1 ? nightlyLines.length : next);
  // A comment block above the next job belongs to that job.
  while (lines.length && (lines[lines.length - 1].trim() === "" || /^  #/.test(lines[lines.length - 1]))) lines.pop();
  return lines;
}

function stepLines(job, name) {
  const start = job.indexOf(`      - name: ${name}`);
  assert.ok(start >= 0, `the job has the step "${name}"`);
  const next = job.findIndex((line, index) => index > start && /^      - /.test(line));
  const lines = job.slice(start, next === -1 ? job.length : next);
  while (lines.length && lines[lines.length - 1].trim() === "") lines.pop();
  return lines;
}

// 1. The pin: one version, and per platform one archive of that version from
// the project's own release, with its sha256 and the binary's place in it.
const pin = JSON.parse(read(PIN));
assert.deepEqual(Object.keys(pin), ["tool", "version", "checksums", "archives"], "the pin's members, in this order");
assert.equal(pin.tool, "nushell");
assert.match(pin.version, /^\d+\.\d+\.\d+$/, "one plain version");
const RELEASE = `https://github.com/nushell/nushell/releases/download/${pin.version}/`;
assert.equal(pin.checksums, `${RELEASE}SHA256SUMS`, "where the release publishes the digests the pin was compared with");
const platforms = Object.keys(pin.archives);
assert.ok(platforms.includes("x86_64-unknown-linux-gnu"), "the nightly runner's platform is pinned");
const digests = new Set();
for (const platform of platforms) {
  const archive = pin.archives[platform];
  assert.deepEqual(Object.keys(archive), ["name", "url", "sha256", "binary"], `${platform}: the archive's members, in this order`);
  assert.equal(archive.name, `nu-${pin.version}-${platform}.tar.gz`, `${platform}: the archive is the pinned version's`);
  assert.equal(archive.url, `${RELEASE}${archive.name}`, `${platform}: the archive comes from that release, over https`);
  assert.match(archive.sha256, /^[0-9a-f]{64}$/, `${platform}: a sha256 in lowercase hex`);
  assert.equal(archive.binary, `nu-${pin.version}-${platform}/nu`, `${platform}: the one member that is unpacked`);
  digests.add(archive.sha256);
}
assert.equal(digests.size, platforms.length, "no two platforms share a digest");

// 2. The job: in the release-stack-budget chain, under the nightly condition, with the
// checkout's rights and no secret; its last step is the rows script and
// nothing lets that step be skipped or fail unseen.
const job = jobLines(JOB);
assert.ok(job.includes(`    name: ${NAME}`));
assert.ok(job.includes("    needs: sdk-host"), "it joins the end of the release-stack-budget chain");
assert.equal(nightlyLines.filter((line) => line === "    needs: sdk-host").length, 1, "and is the only job that follows sdk-host");
assert.equal(nightlyLines.filter((line) => line === `    needs: ${JOB}`).length, 1, "one job follows it: the independent exclusivity checks");
const exclusivity = jobLines("machine-verify-exclusivity");
assert.ok(exclusivity.includes(`    needs: ${JOB}`), "exclusivity follows the Nushell job within the same chain");
assert.ok(exclusivity.includes(CONDITION), "exclusivity also runs after a failed Nushell job, without gating on its result");
assert.ok(job.includes(CONDITION), "it runs every night, after a red predecessor too, and not on a graph-only dispatch");
assert.ok(job.includes("    runs-on: ubuntu-24.04"), "on the platform the pin's first row is for");
assert.equal(job.filter((line) => /timeout-minutes/.test(line)).length, 1, "one time limit");
const permissions = job.indexOf("    permissions:");
assert.ok(permissions > 0 && job[permissions + 1] === "      contents: read" && !/^      \S/.test(job[permissions + 2]), "permissions are contents: read alone");
assert.equal(job.filter((line) => /^\s*permissions:/.test(line)).length, 1, "one permissions block");
assert.ok(!job.some((line) => /write-all|read-all|id-token|secrets\.|github\.token/.test(line) && !/^\s*#/.test(line)), "no wider permission, no secret and no token");
const env = job.indexOf("    env:");
assert.deepEqual(job.slice(env + 1, job.indexOf("    steps:")), ["      RUSTC_WRAPPER: sccache"], "its environment is the compiler wrapper alone");
const stepEnvironments = job.flatMap((line, index) => (line === "        env:" ? [job[index + 1].trim()] : []));
assert.deepEqual(
  stepEnvironments,
  ["HOME: ${{ runner.temp }}/install-action-home-${{ github.job }}"],
  "one step has an environment of its own, the test runner's install; the variable and PATH are set by the rows script, for its one command",
);
assert.equal(job.filter((line) => /^\s+env:/.test(line)).length, 2, "and there is no third environment block");
const steps = job.filter((line) => /^      - /.test(line));
assert.equal(steps[0], "      - name: Checkout", "the checkout comes first");
assert.deepEqual(stepLines(job, CONTRACTS), [`      - name: ${CONTRACTS}`, `        run: node ${SELF}`], "this file runs as a step");
assert.equal(steps[1], `      - name: ${CONTRACTS}`, "right after the checkout");
assert.deepEqual(stepLines(job, STEP), [`      - name: ${STEP}`, `        run: ${COMMAND}`], "the rows step is one whole command and has no condition");
assert.equal(steps[steps.length - 1], `      - name: ${STEP}`, "and it is the job's last step");
assert.deepEqual(job.filter((line) => line.includes("continue-on-error")), ["        continue-on-error: true"], "one tolerated step, the compiler cache's install");
assert.deepEqual(
  job.filter((line) => /^\s+if: /.test(line)),
  [CONDITION, "        if: ${{ steps.sccache.outcome == 'failure' }}"],
  "the job's condition and one conditional step, the compile without the cache",
);
// The job reads the pin only through the fetch script: it states no version,
// no digest and no download address of its own.
for (const [label, text] of [["the job", job.join("\n")], [ROWS, read(ROWS)]]) {
  assert.ok(!text.includes(pin.version), `${label} states no Nushell version of its own`);
  assert.doesNotMatch(text, /[0-9a-f]{64}/, `${label} states no digest of its own`);
  assert.doesNotMatch(text, /releases\/download|curl|wget/, `${label} downloads nothing itself`);
}

// 3. Nightly only: no other workflow names the job, the scripts, the pin or
// the variable, and the lane self-test target that every push and pull
// request runs does not run this file.
const workflows = readdirSync(resolve(root, ".github/workflows")).filter((name) => /\.ya?ml$/.test(name) && name !== "nightly.yml");
assert.ok(workflows.includes("ci.yml") && workflows.includes("meta-ci.yml"));
for (const name of workflows) {
  assert.doesNotMatch(read(`.github/workflows/${name}`), /nushell/i, `${name} must not name Nushell: these rows run nightly and gate nothing`);
}
assert.doesNotMatch(read("Makefile"), /nushell/i, "the Makefile must not name this job's files: its lane self-test target is required by the CI gate");
assert.equal(nightlyLines.filter((line) => line.includes(VARIABLE) && !/^\s*#/.test(line)).length, 0, "the workflow sets the variable nowhere (its comments name it): the rows script does, for its one command");

// 4. Said where a reader looks: the header's coverage list, the job's own
// comment and the reference page.
assert.match(nightly.slice(0, nightly.indexOf("\non:\n")), /^#   nushell-rows\s+- /m, "the header's coverage list has the job");
const start = nightlyLines.indexOf(`  ${JOB}:`);
let top = start;
while (top > 0 && /^  #/.test(nightlyLines[top - 1])) top -= 1;
const told = nightlyLines.slice(top, start).map((line) => line.replace(/^  # ?/, "")).join(" ");
for (const pattern of [
  /default program is Nushell/, /ci\/nushell-pin\.json/, /MEERKAT_REQUIRE_NUSHELL=1/,
  /a row that needs Nushell and finds no `nu` fails/, /passes without running Nushell/,
  /The rows script installs no Nushell on the runner/, /The rows that set the shell to `sh` are under the same filter/,
  /no gate reads its result/, /in no push or pull-request lane/, /one line in the "Nightly failures" issue/,
  /does require this job's command line to stay in this file/,
]) {
  assert.match(told, pattern, `the job's comment says ${pattern}`);
}
// The job's own steps do install tools on the runner (the compiler cache,
// the linker, the test runner): the comment's sentence is about Nushell.
assert.doesNotMatch(told, /installs nothing/, "the job's comment does not say that the job installs nothing");
const page = read("docs/reference/build-and-ci.mdx");
const row = page.split("\n").find((line) => line.startsWith("|") && line.includes(`\`${ROWS}\``));
assert.ok(row, "the reference page has the job's row");
for (const pattern of [
  /`ci\/nushell-pin\.json`/, /`MEERKAT_REQUIRE_NUSHELL=1`/, /a row that needs Nushell and finds no `nu` fails/,
  /installs no Nushell/, /Read by no gate/, /one line in the "Nightly failures" issue/, /\| - \| - \| yes \| - \|$/,
]) {
  assert.match(row, pattern, `the reference page's row says ${pattern}`);
}
// The failure workflow names every failed nightly job, this one too: it
// reads the jobs' conclusions, not a list of names.
const failure = read(".github/workflows/nightly-failure-issue.yml");
assert.ok(
  failure.includes(`failed="$(jq -rs '[.[].jobs[] | select(.conclusion == "failure" or .conclusion == "timed_out" or .conclusion == "cancelled") | .name] | join(", ")' "\${jobs_json}")"`),
  "the failure workflow lists every job that failed, timed out or was cancelled",
);

// 5. The rows the filter selects, read from the sources. Of the library:
// every ignored real-shell row of the shell tool's own tests, each of which
// either takes the Nushell guard or sets the shell to `sh`, so none can
// pass on another shell in a run that asked for Nushell; the job tools'
// rows, which launch `sh`; and the composite tests' Nushell launches, when
// the tree has them. Of the integration target: its ignored rows, which
// launch `sh`. The numbers are printed, since the rows script's
// --no-tests=fail judges the filter as a whole and says nothing of a part
// without rows.
// Every ignore attribute of a source file, with the test it stands on: its
// name, its indent, the module that holds it, its body and the attribute's
// own reason.
function ignoredTests(file) {
  const source = read(file).split("\n");
  return source.flatMap((line, index) => {
    if (!/^\s*#\[(?:ignore\b|cfg_attr\(.*\bignore\b)/.test(line)) return [];
    const at = source.findIndex((later, after) => after > index && /^\s*(?:pub(?:\([a-z]+\))? )?(?:async )?fn /.test(later));
    assert.ok(at > index, `the function an ignore attribute of ${file} stands on is found (line ${index + 1})`);
    const [, indent, name] = /^(\s*)(?:pub(?:\([a-z]+\))? )?(?:async )?fn ([a-z0-9_]+)/.exec(source[at]);
    const end = source.findIndex((later, after) => after > at && later === `${indent}}`);
    assert.ok(end > at, `the end of ${name} is found in ${file}`);
    let module = null;
    for (let above = at - 1; above >= 0 && module === null; above -= 1) {
      const found = /^(\s*)(?:pub(?:\([a-z]+\))? )?mod ([a-z0-9_]+) \{$/.exec(source[above]);
      if (found && found[1].length < indent.length) module = found[2];
    }
    return [{
      file, name, indent, module, body: source.slice(at + 1, end),
      reason: /^\s*#\[ignore = "(.*)"\]$/.exec(line)?.[1] ?? null,
    }];
  });
}
// The filter names a library row by its whole path: the file's module, then
// `tests`, then the name. A row is under it only as a function of the
// file's `tests` module whose name has the prefix.
function underLibraryPath(row, what) {
  assert.ok(
    row.name.startsWith("integration_real_") && row.indent === "    " && row.module === "tests",
    `an ignored test of ${what} is under the filter's path (its tests module, the prefix integration_real_): ${row.name}`,
  );
}

const tool = read(TOOL).split("\n");
const toolRows = ignoredTests(TOOL);
assert.ok(toolRows.length > 0, "the shell tool has ignored real-shell rows");
let guarded = 0;
let onSh = 0;
for (const row of toolRows) {
  underLibraryPath(row, "the shell tool");
  const takesGuard = row.body.some((line) => line === "        if skip_if_no_nu() {" || line === "        let _ = nushell_prerequisite_here();");
  const setsSh = row.body.some((line) => line === '        config.shell = "sh".to_string();');
  assert.ok(takesGuard !== setsSh, `the row takes the Nushell guard or sets the shell to sh, and not both: ${row.name}`);
  if (takesGuard) guarded += 1;
  else onSh += 1;
}
assert.ok(guarded > 0, "rows of the shell tool take the Nushell guard");
assert.equal(tool.filter((line) => line.includes(`"${VARIABLE}"`)).length, 1, "the shell tool's tests read the variable in one place");
// The guard itself: both of its entries go through the one decision, which
// fails a run that asked for Nushell and has none.
const text = tool.join("\n");
assert.ok(
  text.includes("    fn skip_if_no_nu() -> bool {\n        if nushell_prerequisite_here() == NushellPrerequisite::Run {\n"),
  "the skip helper goes through the decision",
);
assert.ok(
  text.includes("        assert_ne!(\n            decision,\n            NushellPrerequisite::Fail,\n"),
  "the decision fails the row where Nushell was asked for and is absent",
);
// The job tools' rows, under the same name prefix in their own modules:
// each launches `sh` on the one job manager fixture, which sets the shell
// and binds the durable stores a background launch needs. A manager without
// them refuses the launch, which is how these rows stood red while no lane
// ran them.
let jobRows = 0;
for (const name of JOB_TOOLS) {
  const rowsOfTool = ignoredTests(`${SHELL}/${name}.rs`);
  assert.ok(rowsOfTool.length > 0, `${name} has ignored real-shell rows`);
  for (const row of rowsOfTool) {
    underLibraryPath(row, name);
    assert.ok(
      row.body.includes("        let jobs = RealShellJobs::on_sh();"),
      `the row runs on the job manager fixture: ${row.name}`,
    );
    jobRows += 1;
  }
}
const jobFixture = read(JOB_FIXTURE).split("\n");
for (const line of [
  "    pub(super) fn on_sh() -> Self {",
  '        config.shell = "sh".to_string();',
  "                .bind_canonical_async_ops(session_id, registry)",
  "                .with_durable_job_runtime(durable),",
]) {
  assert.ok(jobFixture.includes(line), `the job manager fixture holds the whole line: ${line}`);
}
// The integration target's ignored rows launch `sh` through a dispatcher
// built over a durable job runtime; the target's default-lane row keeps the
// dispatcher without one. The filter names them by the target and the
// prefix, so each is a function at the file's top.
const jobsTarget = read(JOBS_TARGET_FILE).split("\n");
const targetRows = ignoredTests(JOBS_TARGET_FILE);
assert.ok(targetRows.length > 0, `${JOBS_TARGET} has ignored real-shell rows`);
for (const row of targetRows) {
  assert.ok(
    row.name.startsWith("integration_real_") && row.indent === "",
    `an ignored test of ${JOBS_TARGET} is under the filter's prefix, at the file's top: ${row.name}`,
  );
  assert.ok(
    row.body.includes("    let dispatcher = create_dispatcher_with_durable_shell(&temp_dir)?;"),
    `the row runs on the dispatcher with the durable shell: ${row.name}`,
  );
}
for (const line of [
  "    let dispatcher = CompositeDispatcher::new_with_ops_lifecycle_and_durable_shell(",
  "        Some(durable),",
]) {
  assert.ok(jobsTarget.includes(line), `${JOBS_TARGET} holds the whole line: ${line}`);
}
// The composite tests' Nushell launches find the program through one helper
// that fails the row where it is not on PATH. Every ignored test of that
// file with Nushell in its name must be under the filter's path for them
// (a function at the file's top with the prefix) and call the helper for
// `nu`, so none can join the filter and pass without Nushell. The file's
// other ignored tests are judged with every other file's, below.
let launches = 0;
const compositeRows = existsSync(resolve(root, COMPOSITE)) ? ignoredTests(COMPOSITE) : [];
for (const row of compositeRows.filter((candidate) => candidate.name.includes("nushell"))) {
  assert.ok(
    row.name.startsWith("a_nushell_launch_") && row.indent === "",
    `an ignored Nushell row of the composite tests is under the filter's prefix for them, at the file's top: ${row.name}`,
  );
  assert.ok(
    row.body.some((inside) => inside.includes('program_on_path("nu")')),
    `the row finds Nushell through the helper that fails without it: ${row.name}`,
  );
  launches += 1;
}
if (launches > 0) {
  assert.ok(
    read(COMPOSITE).includes('fn program_on_path(name: &str) -> PathBuf {\n    which::which(name)\n        .unwrap_or_else(|_| panic!("this row launches `{name}`: put it on PATH for the run"))\n}'),
    "the helper fails the row where the program is not on PATH",
  );
}
console.log(
  `rows under the filter, by the sources: ${toolRows.length} of the shell tool (${guarded} take the Nushell guard, ${onSh} set sh), ` +
    `${jobRows} of the job tools (on sh, on the job manager fixture), ` +
    `${launches} Nushell launches of the composite tests` +
    (launches === 0 ? " (that prefix selects no row on this tree)" : "") +
    `, ${targetRows.length} of the integration target ${JOBS_TARGET} (on sh, on the dispatcher with the durable shell)`,
);

// Every other ignored test of meerkat-tools is named here, so a new ignored
// test is either a row under the filter, held to its form above, or is
// added to this list by hand. Why each is outside: the zsh launch needs
// zsh, which the job does not install; the three custody tests are helper
// roles that their parent tests run as child processes. The contract judges
// the names only; the line it prints gives each test's own ignore reason,
// as its source states it.
const OUTSIDE = [
  "a_zsh_launch_passes_the_text_on_to_the_command",
  "custody_gateway_child_role",
  "custody_foreign_namespace_host_role",
  "custody_foreign_procfs_host_role",
];
function rustFiles(dir) {
  return readdirSync(resolve(root, dir), { withFileTypes: true }).flatMap((entry) =>
    entry.isDirectory() ? rustFiles(`${dir}/${entry.name}`) : entry.name.endsWith(".rs") ? [`${dir}/${entry.name}`] : [],
  );
}
const heldAbove = new Set([TOOL, ...JOB_TOOLS.map((name) => `${SHELL}/${name}.rs`), JOBS_TARGET_FILE]);
const outsideFound = new Map();
for (const file of [...rustFiles("crates/meerkat-tools/src"), ...rustFiles("crates/meerkat-tools/tests")]) {
  if (heldAbove.has(file)) continue;
  for (const row of ignoredTests(file)) {
    if (file === COMPOSITE && row.name.includes("nushell")) continue;
    assert.ok(OUTSIDE.includes(row.name), `an ignored test of meerkat-tools is under the filter or named as outside it: ${file} ${row.name}`);
    outsideFound.set(row.name, row.reason);
  }
}
for (const name of OUTSIDE) assert.ok(outsideFound.has(name), `a test named as outside the filter is still an ignored test: ${name}`);
console.log(
  `ignored tests of meerkat-tools outside the filter, each named, with its own ignore reason: ${OUTSIDE.map((name) => `${name} ("${outsideFound.get(name)}")`).join("; ")}`,
);

// 6. The rows script, as text and as run against stand-ins: it fetches
// through the fetch script alone, runs one Cargo command with the fetched
// directory in front of PATH and the variable set, and its status is that
// command's.
const rows = read(ROWS);
for (const line of [
  `nu="$(python3 -I ${FETCH} "\${dir}")"`,
  `filter='${FILTER}'`,
  `PATH="\${nu_dir}:\${PATH}" ${VARIABLE}=1 ./scripts/repo-cargo nextest run \\`,
  `  ${TARGETS} \\`,
  '  --run-ignored ignored-only -E "${filter}" \\',
  "  --locked --no-tests=fail --no-fail-fast \\",
]) {
  assert.ok(rows.split("\n").includes(line), `the rows script holds the whole line: ${line}`);
}
assert.equal((rows.match(/repo-cargo/g) || []).length, 1, "one Cargo command");
assert.doesNotMatch(rows, /\|\| true|set \+e|continue/, "nothing swallows a failure");

function scratch() {
  return mkdtempSync(join(tmpdir(), "nightly-nushell-"));
}

function runRows({ fetchStatus = 0, cargoStatus = 0, version = pin.version, args = null, cwd = null }) {
  const work = scratch();
  try {
    mkdirSync(join(work, "scripts"));
    cpSync(resolve(root, ROWS), join(work, ROWS));
    const fetched = join(work, "fetched", "nu-dir");
    mkdirSync(fetched, { recursive: true });
    writeFileSync(join(fetched, "nu"), `#!/bin/sh\necho ${version}\n`);
    chmodSync(join(fetched, "nu"), 0o755);
    const calls = join(work, "calls");
    writeFileSync(
      join(work, FETCH),
      `import sys\nopen(${JSON.stringify(calls)}, "a").write("fetch " + " ".join(sys.argv[1:]) + "\\n")\n` +
        (fetchStatus === 0 ? `print(${JSON.stringify(join(fetched, "nu"))})\n` : `sys.exit(${fetchStatus})\n`),
    );
    writeFileSync(
      join(work, "scripts", "repo-cargo"),
      `#!/usr/bin/env bash\n{ echo "cargo $*"; echo "variable=\${${VARIABLE}:-unset}"; echo "nu=$(command -v nu)"; } >> ${JSON.stringify(calls)}\nexit ${cargoStatus}\n`,
    );
    chmodSync(join(work, "scripts", "repo-cargo"), 0o755);
    const target = join(work, "target-dir");
    const run = spawnSync("bash", [join(work, ROWS), ...(args ?? [target])], {
      encoding: "utf8",
      env: { PATH: process.env.PATH, HOME: work },
      ...(cwd ? { cwd } : {}),
    });
    return { run, calls: existsSync(calls) ? readFileSync(calls, "utf8").trim().split("\n") : [], target, nu: join(fetched, "nu") };
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

{
  const { run, calls, target, nu } = runRows({});
  assert.equal(run.status, 0, `the rows script passes when Cargo passes (${run.stderr})`);
  assert.deepEqual(
    calls,
    [
      `fetch ${target}`,
      `cargo nextest run ${TARGETS} --run-ignored ignored-only -E ${FILTER} --locked --no-tests=fail --no-fail-fast --status-level all --final-status-level fail --success-output immediate`,
      "variable=1",
      `nu=${nu}`,
    ],
    "one fetch into the directory it was given, then one Cargo command that sees the variable and finds the fetched nu first",
  );
  assert.match(run.stdout, new RegExp(`pinned Nushell: ${nu.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")} \\(version ${pin.version.replace(/\./g, "\\.")}\\)`), "it prints the binary and its version");
}
{
  const { run, calls } = runRows({ cargoStatus: 100 });
  assert.equal(run.status, 100, "a red row fails the script with Cargo's own status");
  assert.equal(calls.length, 4);
}
{
  const { run, calls, target } = runRows({ fetchStatus: 1 });
  assert.notEqual(run.status, 0, "a refused fetch fails the script");
  assert.deepEqual(calls, [`fetch ${target}`], "and no row runs");
}
{
  const { run, calls } = runRows({ args: [] });
  assert.equal(run.status, 2, "no directory: a usage error");
  assert.deepEqual(calls, [], "and nothing runs");
}
{
  // A relative directory is the caller's, not the repository's: the script
  // changes to the repository root only after it has read it.
  const from = scratch();
  try {
    const { run, calls } = runRows({ args: ["pinned here"], cwd: from });
    assert.equal(run.status, 0, `a relative directory is taken (${run.stderr})`);
    assert.equal(calls[0], `fetch ${join(from, "pinned here")}`, "from the directory the script was called from");
  } finally {
    rmSync(from, { recursive: true, force: true });
  }
}

// 7. The fetch script against a fixture archive on disk (no network): it
// verifies the digest before it unpacks, unpacks the one binary, checks the
// binary's own version line and prints the binary's path as its only output.
const python = (args, options = {}) => spawnSync("python3", ["-I", resolve(root, FETCH), ...args], { encoding: "utf8", ...options });
const platformRun = python(["--print-platform"]);
assert.equal(platformRun.status, 0, `the fetch script names this host's platform (${platformRun.stderr})`);
const platform = platformRun.stdout.trim();
assert.match(platform, /^[a-z0-9_]+-[a-z]+-[a-z]+(-[a-z]+)?$/);
assert.equal(python([]).status, 2, "no directory: a usage error");

function fixture({ version = "9.9.9", prints = version, member = null, sha256 = null, url = null, forPlatform = platform, binary = null, notAnArchive = false }) {
  const work = scratch();
  const top = `nu-${version}-${forPlatform}`;
  const name = `${top}.tar.gz`;
  mkdirSync(join(work, "source", top), { recursive: true });
  writeFileSync(join(work, "source", top, member ?? "nu"), `#!/bin/sh\necho ${prints}\n`);
  chmodSync(join(work, "source", top, member ?? "nu"), 0o755);
  writeFileSync(join(work, "source", top, "README.txt"), "a second member that is never unpacked\n");
  const archive = join(work, name);
  if (notAnArchive) {
    writeFileSync(archive, "these bytes are no gzip tar\n");
  } else {
    const packed = spawnSync("tar", ["-czf", archive, "-C", join(work, "source"), top], { encoding: "utf8" });
    assert.equal(packed.status, 0, packed.stderr);
  }
  const actual = createHash("sha256").update(readFileSync(archive)).digest("hex");
  const pinPath = join(work, "pin.json");
  writeFileSync(
    pinPath,
    JSON.stringify({
      tool: "nushell",
      version,
      checksums: "unused by the fetch script",
      archives: { [forPlatform]: { name, url: url ?? pathToFileURL(archive).href, sha256: sha256 ?? actual, binary: binary ?? `${top}/nu` } },
    }),
  );
  const into = join(work, "into");
  return { work, archive, pinPath, into, top, name, actual };
}

const files = (dir) => (existsSync(dir) ? readdirSync(dir, { recursive: true }).map(String).sort() : []);

{
  const f = fixture({});
  try {
    const run = python(["--pin", f.pinPath, f.into]);
    assert.equal(run.status, 0, `the pinned archive is fetched (${run.stderr})`);
    const binary = join(f.into, f.top, "nu");
    assert.equal(run.stdout, `${binary}\n`, "the binary's absolute path is the only output line");
    assert.deepEqual(files(f.into), [f.name, f.top, `${f.top}/nu`].sort(), "the directory holds the archive and the one binary, nothing else of the archive");
    assert.ok(statSync(binary).mode & 0o100, "the binary can be run");
    assert.equal(spawnSync(binary, ["--version"], { encoding: "utf8" }).stdout, "9.9.9\n");
    assert.match(run.stderr, new RegExp(`sha256 ${f.actual}`), "the digest it verified is printed beside the output");
    // A second call finds the verified archive and fetches nothing.
    rmSync(f.archive);
    const again = python(["--pin", f.pinPath, f.into]);
    assert.equal(again.status, 0, `a verified archive in the directory is used again (${again.stderr})`);
    assert.equal(again.stdout, `${binary}\n`);
  } finally {
    rmSync(f.work, { recursive: true, force: true });
  }
}
// A refusal that comes after the script reached the archive: it is said in
// one line, no path is printed, and DIR holds no binary of the pinned
// version and no partial file.
for (const [label, options, said] of [
  ["a digest that is not the pinned one", { sha256: "0".repeat(64) }, /sha256 [0-9a-f]{64} is not the pinned 0{64}/],
  ["an archive without the pinned member", { member: "not-nu" }, /has no member/],
  ["a binary of another version", { prints: "9.9.8" }, /prints version "9\.9\.8", the pin says "9\.9\.9"/],
  ["an archive that is no gzip tar", { notAnArchive: true }, /cannot be read or unpacked/],
]) {
  const f = fixture(options);
  try {
    const run = python(["--pin", f.pinPath, f.into]);
    assert.equal(run.status, 1, `${label}: refused (${run.stderr})`);
    assert.equal(run.stdout, "", `${label}: no path is printed`);
    assert.match(run.stderr, said, `${label}: it says why`);
    assert.doesNotMatch(run.stderr, /Traceback/, `${label}: a refusal, not a crash`);
    assert.ok(existsSync(f.into), `${label}: the script had reached the directory`);
    assert.ok(!files(f.into).some((name) => name.endsWith("/nu") || name.endsWith(".part")), `${label}: no binary and no partial file is left (${files(f.into)})`);
  } finally {
    rmSync(f.work, { recursive: true, force: true });
  }
}
// A refusal that comes before that: nothing is written, DIR is not even
// created.
for (const [label, options, said] of [
  ["a pin without this platform", { forPlatform: "riscv64gc-unknown-none-elf" }, /has no archive for/],
  ["an address that is neither https nor a file of a fixture pin", { url: "http://example.invalid/nu.tar.gz" }, /refused address/],
  ["a member outside the archive's own directory", { binary: "../nu" }, /refused member/],
]) {
  const f = fixture(options);
  try {
    const run = python(["--pin", f.pinPath, f.into]);
    assert.equal(run.status, 1, `${label}: refused (${run.stderr})`);
    assert.equal(run.stdout, "", `${label}: no path is printed`);
    assert.match(run.stderr, said, `${label}: it says why`);
    assert.ok(!existsSync(f.into), `${label}: the directory is not created`);
  } finally {
    rmSync(f.work, { recursive: true, force: true });
  }
}
// What an earlier call left. A later refusal that reaches the archive takes
// this version's binary away (it is rebuilt from a verified archive or not
// at all); a refusal before that leaves the directory as it was.
{
  const f = fixture({});
  try {
    const binary = join(f.into, f.top, "nu");
    assert.equal(python(["--pin", f.pinPath, f.into]).status, 0);
    assert.ok(existsSync(binary), "an earlier call's binary is there");
    const pinned = JSON.parse(readFileSync(f.pinPath, "utf8"));
    const elsewhere = { ...pinned, archives: { "riscv64gc-unknown-none-elf": pinned.archives[platform] } };
    writeFileSync(f.pinPath, JSON.stringify(elsewhere));
    const early = python(["--pin", f.pinPath, f.into]);
    assert.equal(early.status, 1, `a pin without this platform is refused (${early.stderr})`);
    assert.ok(existsSync(binary), "a refusal before the archive leaves the earlier call's binary where it was");
    pinned.archives[platform].sha256 = "0".repeat(64);
    writeFileSync(f.pinPath, JSON.stringify(pinned));
    const late = python(["--pin", f.pinPath, f.into]);
    assert.equal(late.status, 1, `another pinned digest is refused (${late.stderr})`);
    assert.match(late.stderr, /is not the pinned 0{64}/);
    assert.ok(!existsSync(binary), "a refusal at the archive takes the earlier call's binary of this version away");
    assert.ok(!files(f.into).some((name) => name.endsWith(".part")), "and leaves no partial file");
  } finally {
    rmSync(f.work, { recursive: true, force: true });
  }
}
// Without --pin the script reads the tree's pin, whose addresses part 1
// holds to https on the project's release; a file address is taken only
// from a pin named on the command line.
assert.ok(read(FETCH).includes(`"${PIN.split("/")[1]}"`) && read(FETCH).includes('"ci"'), "the fetch script's default pin is the tree's");

console.log("nightly Nushell job: contracts hold");
