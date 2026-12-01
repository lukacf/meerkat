"use strict";

// Rows for typecheck-vitest.cjs itself. The whole-program check of the real
// test files is the script's own run; these rows judge its rules on small
// projects written to a temporary directory, each compiled for real.

const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { pathToFileURL } = require("node:url");
const test = require("node:test");

const { includePatterns, judge, programFiles } = require("./typecheck-vitest.cjs");

const SCRIPT = path.join(__dirname, "typecheck-vitest.cjs");
const UNSOUND = { file: "tests/unsound.vitest.test.ts", code: 2322, message: "Type 'string' is not assignable to type 'number'." };

/** A project with one sound test file, one with a type error, and a setup file. */
function project(t, { baseline, contracts, include = ["tests/**/*.vitest.test.{ts,tsx}"], settings = {} }) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "typecheck-vitest-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const write = (name, text) => {
    fs.mkdirSync(path.dirname(path.join(dir, name)), { recursive: true });
    fs.writeFileSync(path.join(dir, name), text);
  };
  write("vitest.config.mjs", `export default { root: ".", test: ${JSON.stringify({ include, setupFiles: ["setup.ts"], ...settings })} };\n`);
  write("tsconfig.vitest.json", JSON.stringify({ compilerOptions: {
    target: "ES2022", module: "ESNext", moduleResolution: "Bundler", strict: false, noEmit: true, skipLibCheck: true, types: [],
  } }));
  write("setup.ts", "export {};\n");
  write("tests/sound.vitest.test.ts", "export const sound: number = 1;\n");
  write("tests/unsound.vitest.test.ts", 'export const count: number = "one";\n');
  write("typecheck-vitest-baseline.json", JSON.stringify({ diagnostics: baseline }));
  if (contracts) write("typecheck-contracts-baseline.json", JSON.stringify({ diagnostics: contracts }));
  return dir;
}

const check = (dir) => spawnSync(process.execPath, [SCRIPT, "--project", dir], { encoding: "utf8" });

test("a new type error in a vitest file fails the check and is printed", (t) => {
  const result = check(project(t, { baseline: [] }));
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /tests\/unsound\.vitest\.test\.ts/);
  assert.match(result.stderr, /TS2322/);
  assert.match(result.stdout, /: 2 vitest files and 1 setup files; 1 new errors, 0 documented pre-existing diagnostics\.\n$/);
});

test("a documented error passes, and the count is printed", (t) => {
  const result = check(project(t, { baseline: [{ ...UNSOUND, count: 1 }] }));
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stderr, "");
  assert.match(result.stdout, /; 0 new errors, 1 documented pre-existing diagnostics\.\n$/);
});

test("an entry whose error is gone fails the check: the baseline is exact", (t) => {
  const paid = { ...UNSOUND, file: "tests/sound.vitest.test.ts", count: 1 };
  const result = check(project(t, { baseline: [{ ...UNSOUND, count: 1 }, paid] }));
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /^no longer present, remove it from typecheck-vitest-baseline\.json: tests\/sound\.vitest\.test\.ts TS2322 x1: /m);
  assert.match(result.stdout, /; 0 new errors, 1 documented pre-existing diagnostics, 1 baseline diagnostics no longer present\.\n$/);
});

test("a diagnostic the contracts check documents is neither required nor refused", (t) => {
  const seen = check(project(t, { baseline: [], contracts: [{ ...UNSOUND, count: 1 }] }));
  assert.equal(seen.status, 0, seen.stderr);
  assert.match(seen.stdout, /; 0 new errors, 0 documented pre-existing diagnostics \(and 1 the contracts check documents\)\.\n$/);
  const absent = { ...UNSOUND, file: "tests/sound.vitest.test.ts", count: 1 };
  const unseen = check(project(t, { baseline: [{ ...UNSOUND, count: 1 }], contracts: [absent] }));
  assert.equal(unseen.status, 0, unseen.stderr);
});

test("an entry both baselines hold is refused", (t) => {
  const result = check(project(t, { baseline: [{ ...UNSOUND, count: 1 }], contracts: [{ ...UNSOUND, count: 1 }] }));
  assert.equal(result.status, 2);
  assert.match(result.stderr, /typecheck-vitest-baseline\.json repeats 1 entries of typecheck-contracts-baseline\.json/);
});

test("a file vitest's list names and the tree does not hold is refused", (t) => {
  const result = check(project(t, { baseline: [], include: ["tests/**/*.vitest.test.ts", "tests/absent.test.ts"] }));
  assert.equal(result.status, 2);
  assert.match(result.stderr, /named in vitest\.config\.mjs and not found: tests\/absent\.test\.ts/);
});

test("a vitest setting that gives the pass files beyond its include list is refused", (t) => {
  for (const setting of ["projects", "workspace", "includeSource", "dir"]) {
    const result = check(project(t, { baseline: [], settings: { [setting]: ["tests/**/*.ts"] } }));
    assert.equal(result.status, 2, setting);
    assert.match(result.stderr, new RegExp(`vitest\\.config\\.mjs sets test\\.${setting}: files this check does not read`));
  }
});

test("a baseline entry without a positive whole count is refused", (t) => {
  for (const count of [0, 1.5, -1, "1", undefined]) {
    const result = check(project(t, { baseline: [{ ...UNSOUND, count }] }));
    assert.equal(result.status, 2, String(count));
    assert.match(result.stderr, /typecheck-vitest-baseline\.json entry 1 is not a file, a code, a message and a positive whole count/);
  }
  const contracts = check(project(t, { baseline: [], contracts: [{ ...UNSOUND, count: 0 }] }));
  assert.equal(contracts.status, 2);
  assert.match(contracts.stderr, /typecheck-contracts-baseline\.json entry 1 is not a file/);
});

test("the baseline counts: one more copy of a documented error is new, one fewer is an entry left", () => {
  const twice = [UNSOUND, UNSOUND];
  assert.deepEqual(judge(twice, [{ ...UNSOUND, count: 2 }], []), { fresh: [], known: 2, elsewhere: 0, paid: [] });
  assert.deepEqual(judge(twice, [{ ...UNSOUND, count: 1 }], []), { fresh: [1], known: 1, elsewhere: 0, paid: [] });
  assert.deepEqual(judge([UNSOUND], [{ ...UNSOUND, count: 2 }], []), { fresh: [], known: 1, elsewhere: 0, paid: [{ ...UNSOUND, count: 1 }] });
  // The same words in another file, or under another code, are another error.
  assert.deepEqual(judge([{ ...UNSOUND, file: "tests/other.test.ts" }], [{ ...UNSOUND, count: 1 }], []).fresh, [0]);
  assert.deepEqual(judge([{ ...UNSOUND, code: 2345 }], [{ ...UNSOUND, count: 1 }], []).fresh, [0]);
});

test("vitest's include patterns are read whole or refused", () => {
  assert.deepEqual(includePatterns("console/src/lib/one.test.tsx"), ["console/src/lib/one.test.tsx"]);
  assert.deepEqual(includePatterns("console/src/**/*.vitest.test.{ts,tsx}"),
    ["console/src/**/*.vitest.test.ts", "console/src/**/*.vitest.test.tsx"]);
  assert.deepEqual(includePatterns("{a,b}/x.{ts,tsx}"), ["a/x.ts", "a/x.tsx", "b/x.ts", "b/x.tsx"]);
  for (const unread of ["!console/src/skip.test.ts", "console/src/[ab].test.ts", "console/src/?(a).test.ts", "console/src/{a.test.ts", ""]) {
    assert.throws(() => includePatterns(unread), /vitest include pattern/, unread);
  }
});

test("every pattern of the Console's own vitest include list is one the check reads", async () => {
  const vitest = (await import(pathToFileURL(path.join(__dirname, "vitest.config.mjs")).href)).default;
  const patterns = vitest.test.include.flatMap(includePatterns);
  assert.ok(patterns.length > vitest.test.include.length, "the suffix globs are written out");
  assert.ok(patterns.every((pattern) => /\.tsx?$/.test(pattern)), "every pattern names TypeScript files");
});

// The check hands vitest's include list to TypeScript, whose matching is not
// vitest's (dot directories, default excludes, a workspace file beside the
// configuration). So the files are compared outright: vitest is asked which
// files its pass would run, and the program must hold exactly those.
test("the program's files are exactly the files vitest itself lists for the pass", async () => {
  const { createVitest } = await import("vitest/node");
  const vitest = await createVitest("test", { config: path.join(__dirname, "vitest.config.mjs"), watch: false });
  try {
    const listed = (await vitest.globTestSpecifications()).map((specification) => specification.moduleId).sort();
    const { files } = await programFiles(__dirname);
    assert.ok(listed.length > 0, "vitest lists files");
    assert.deepEqual([...files].sort(), listed);
  } finally {
    await vitest.close();
  }
});
