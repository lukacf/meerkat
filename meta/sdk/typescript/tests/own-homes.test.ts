/**
 * The homes of this suite's runs: `own-homes.ts` and the runner of
 * `npm test`, `scripts/run-tests.cjs`. No row starts a gateway.
 */
import { it } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { asStarted, enterOwnHomes } from "./own-homes.js";

const sdk = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const HOMES = [
  "HOME", "USERPROFILE", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME",
  "LOCALAPPDATA", "APPDATA",
];

function scratch(t: { after: (fn: () => void) => void }, prefix: string): string {
  const dir = mkdtempSync(join(tmpdir(), prefix));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

it("enterOwnHomes leaves an allow list with homes under the row's directory, and puts the rest back", (t) => {
  const dir = scratch(t, "meta-own-homes-");
  const before = { ...process.env };
  process.env.META_OWN_HOMES_ROW_ONLY = "not passed on";
  t.after(() => {
    delete process.env.META_OWN_HOMES_ROW_ONLY;
  });
  const leave = enterOwnHomes(dir);
  try {
    for (const name of HOMES) {
      assert.equal(process.env[name], join(dir, name.toLowerCase()), name);
      assert.ok(existsSync(process.env[name] as string), name);
    }
    assert.equal(process.env.META_OWN_HOMES_ROW_ONLY, undefined);
    assert.equal(process.env.PATH, before.PATH);
    const allowed = new Set([
      ...HOMES, "PATH", "SystemRoot", "LANG", "LC_ALL", "LC_CTYPE", "TMPDIR",
      "META_GATEWAY_STDERR", "META_GATEWAY_STDERR_FILE",
    ]);
    assert.deepEqual(Object.keys(process.env).filter((name) => !allowed.has(name)), []);
  } finally {
    leave();
  }
  assert.deepEqual({ ...process.env }, { ...before, META_OWN_HOMES_ROW_ONLY: "not passed on" });
});

it("asStarted returns the environment as it is outside the runner", () => {
  const env = { HOME: "/a/home", XDG_CACHE_HOME: "/a/cache" };
  assert.equal(asStarted(env), env);
});

it("asStarted puts the caller's homes back and keeps a home the row set itself", () => {
  const told = JSON.stringify({ run: "/run/home", callers: { HOME: "/caller", XDG_CACHE_HOME: "/caller/cache" } });
  const started = asStarted({
    META_SDK_TEST_HOMES: told,
    PATH: "/bin",
    // The runner's values.
    HOME: "/run/home",
    USERPROFILE: "/run/home",
    LOCALAPPDATA: "/run/home",
    APPDATA: "/run/home",
    // A home the row set itself.
    XDG_STATE_HOME: "/row/state",
  });
  assert.deepEqual(started, {
    META_SDK_TEST_HOMES: told,
    PATH: "/bin",
    HOME: "/caller",
    XDG_CACHE_HOME: "/caller/cache",
    XDG_STATE_HOME: "/row/state",
  });
});

/** One run of the runner on a test file written for it. */
function runOf(dir: string, body: string): { status: number | null; stdout: string; stderr: string } {
  const file = join(dir, "written.test.ts");
  writeFileSync(file, [
    'import { it } from "node:test";',
    'import assert from "node:assert/strict";',
    'import { readdirSync, writeFileSync } from "node:fs";',
    'import { join } from "node:path";',
    body,
    "",
  ].join("\n"));
  const env: NodeJS.ProcessEnv = { ...process.env, XDG_STATE_HOME: join(dir, "callers-state") };
  // Node's test runner runs no file when it is started from inside a test
  // of another run, which it knows by this variable.
  delete env.NODE_TEST_CONTEXT;
  const run = spawnSync(process.execPath, [join(sdk, "scripts", "run-tests.cjs"), "--test-reporter=tap", file], {
    encoding: "utf8", env,
  });
  return { status: run.status, stdout: run.stdout, stderr: run.stderr };
}

/** The written file's one test ran and passed. */
function ranAndPassed(run: { stdout: string; stderr: string }): void {
  assert.match(run.stdout, /^# tests 1$/m, run.stdout + run.stderr);
  assert.match(run.stdout, /^# pass 1$/m, run.stdout + run.stderr);
}

it("the runner gives a test process an empty home that is not the caller's, and says which the caller had", (t) => {
  const dir = scratch(t, "meta-runner-");
  const run = runOf(dir, `
it("has the run's home", () => {
  const told = JSON.parse(process.env.META_SDK_TEST_HOMES as string);
  assert.equal(process.env.HOME, told.run);
  assert.notEqual(told.run, told.callers.HOME);
  assert.deepEqual(readdirSync(told.run), []);
  for (const name of ["USERPROFILE", "LOCALAPPDATA", "APPDATA"]) assert.equal(process.env[name], told.run, name);
  assert.equal(told.callers.XDG_STATE_HOME, ${JSON.stringify(join(dir, "callers-state"))});
  for (const name of ["XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME"]) {
    assert.equal(process.env[name], undefined, name);
  }
  assert.ok(process.env.RUSTUP_HOME);
});`);
  ranAndPassed(run);
  assert.equal(run.status, 0, run.stderr);
  assert.ok(!run.stderr.includes("left files"), run.stderr);
});

it("the runner fails a run whose tests pass and leave a file in its home", (t) => {
  const dir = scratch(t, "meta-runner-");
  const run = runOf(dir, `
it("leaves a file", () => {
  writeFileSync(join(process.env.HOME as string, "left-behind"), "");
});`);
  ranAndPassed(run);
  const said = /the tests left files in the run's home (\S+) \(ENOTEMPTY\)/.exec(run.stderr);
  assert.ok(said, run.stderr);
  // The runner keeps such a home; this row made it and removes it.
  t.after(() => rmSync(said[1], { recursive: true, force: true }));
  assert.deepEqual(readdirSync(said[1]), ["left-behind"]);
  assert.equal(run.status, 1, run.stderr);
});

it("the runner passes its flags before the files it finds itself, where node reads them", (t) => {
  // With no file named the runner runs every test file beside it, so this
  // row runs a copy of the runner in a directory with two test files of its
  // own. Each file holds a test the name pattern chooses and one it leaves
  // out, which fails when it runs.
  const dir = scratch(t, "meta-runner-");
  mkdirSync(join(dir, "scripts"));
  mkdirSync(join(dir, "tests"));
  copyFileSync(join(sdk, "scripts", "run-tests.cjs"), join(dir, "scripts", "run-tests.cjs"));
  for (const name of ["first", "second"]) {
    writeFileSync(join(dir, "tests", `${name}.test.ts`), [
      'import { it } from "node:test";',
      'import assert from "node:assert/strict";',
      `it("chosen in the ${name} file", () => {});`,
      `it("left out in the ${name} file", () => assert.fail("a test the name pattern leaves out ran"));`,
      "",
    ].join("\n"));
  }
  const env: NodeJS.ProcessEnv = {
    ...process.env,
    // The copy asks for the runner's tsx, which is where this suite has it.
    NODE_PATH: [join(sdk, "node_modules"), process.env.NODE_PATH].filter(Boolean).join(delimiter),
  };
  // As in runOf: node's runner runs no file from inside another run's test.
  delete env.NODE_TEST_CONTEXT;
  const run = spawnSync(process.execPath, [
    join(dir, "scripts", "run-tests.cjs"), "--test-reporter=tap", "--test-name-pattern=chosen",
  ], { encoding: "utf8", env });
  const said = run.stdout + run.stderr;
  for (const name of ["first", "second"]) {
    assert.match(run.stdout, new RegExp(`^\\s*ok \\d+ - chosen in the ${name} file$`, "m"), said);
  }
  assert.match(run.stdout, /^# pass 2$/m, said);
  assert.match(run.stdout, /^# fail 0$/m, said);
  assert.equal(run.status, 0, said);
});
