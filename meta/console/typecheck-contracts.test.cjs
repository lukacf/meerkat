"use strict";

// Rows for typecheck-contracts.cjs itself, each on a small project written
// to a temporary directory and compiled for real. The check of the Console's
// own contract fixtures is the script's run.

const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");

const SCRIPT = path.join(__dirname, "typecheck-contracts.cjs");
const WORDS = "Type 'string' is not assignable to type 'number'.";

/** A project with one sound file and one with a type error; the check names
 * files from the project's parent, as it does for the Console. */
function project(t, baseline) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "typecheck-contracts-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const write = (name, text) => {
    fs.mkdirSync(path.dirname(path.join(dir, name)), { recursive: true });
    fs.writeFileSync(path.join(dir, name), text);
  };
  write("tsconfig.contracts.json", JSON.stringify({
    compilerOptions: { target: "ES2022", module: "ESNext", moduleResolution: "Bundler", strict: false, noEmit: true, skipLibCheck: true, types: [] },
    files: ["src/sound.ts", "src/unsound.ts"],
  }));
  write("src/sound.ts", "export const sound: number = 1;\n");
  write("src/unsound.ts", 'export const count: number = "one";\n');
  const entry = (file, count) => ({ file: `${path.basename(dir)}/src/${file}`, code: 2322, message: WORDS, count });
  write("typecheck-contracts-baseline.json", JSON.stringify({ diagnostics: baseline(entry) }));
  return dir;
}

const check = (dir) => spawnSync(process.execPath, [SCRIPT, "--project", dir], { encoding: "utf8" });

test("a new type error fails the check and is printed", (t) => {
  const result = check(project(t, () => []));
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /src\/unsound\.ts/);
  assert.match(result.stderr, /TS2322/);
  assert.match(result.stdout, /; 1 new errors, 0 documented pre-existing diagnostics\.\n$/);
});

test("a documented error passes, and the count is printed", (t) => {
  const result = check(project(t, (entry) => [entry("unsound.ts", 1)]));
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stderr, "");
  assert.match(result.stdout, /; 0 new errors, 1 documented pre-existing diagnostics\.\n$/);
});

test("an entry whose error is gone fails the check: the baseline is exact", (t) => {
  const result = check(project(t, (entry) => [entry("unsound.ts", 1), entry("sound.ts", 1)]));
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /^no longer present, remove it from typecheck-contracts-baseline\.json: \S+\/src\/sound\.ts TS2322 x1: /m);
  assert.match(result.stdout, /; 0 new errors, 1 documented pre-existing diagnostics, 1 baseline diagnostics no longer present\.\n$/);
});

test("an entry counted once too many fails the check by the count left", (t) => {
  const result = check(project(t, (entry) => [entry("unsound.ts", 2)]));
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /^no longer present, remove it from typecheck-contracts-baseline\.json: \S+\/src\/unsound\.ts TS2322 x1: /m);
});
