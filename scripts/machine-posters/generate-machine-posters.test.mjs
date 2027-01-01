import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const repo = fileURLToPath(new URL("../../", import.meta.url));
const generator = "scripts/machine-posters/generate-machine-posters.mjs";

test("poster freshness is read-only and independent of the compiled alphabet", (t) => {
  // The generator resolves paths relative to its own file. Only its inputs
  // are shared with the checkout, so even regeneration stays in scratch.
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "machine-posters-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  for (const dir of ["crates", "specs"]) {
    fs.symlinkSync(path.join(repo, dir), path.join(root, dir), "junction");
  }
  fs.mkdirSync(path.dirname(path.join(root, generator)), { recursive: true });
  fs.copyFileSync(path.join(repo, generator), path.join(root, generator));
  const output = path.join(root, "docs/internal/machine-posters");

  function run(status, ...args) {
    const result = spawnSync(process.execPath, [generator, ...args], { cwd: root, encoding: "utf8" });
    assert.equal(result.status, status, result.stderr);
    return result;
  }

  const missing = run(1, "--check-freshness");
  assert.match(missing.stderr, /stale: .*index\.html/);
  assert.equal(fs.existsSync(output), false);

  run(0);
  const files = fs.readdirSync(output);
  // A rewrite of identical bytes must also fail this check.
  for (const file of files) fs.utimesSync(path.join(output, file), 1, 1);
  const fresh = run(0, "--check-freshness");
  assert.match(fresh.stdout, /byte-matches a fresh render/);
  assert.doesNotMatch(fresh.stdout, /canonical/);
  for (const args of [["--check"], ["--check-freshness", "--check"]]) {
    assert.match(run(1, ...args).stderr, /missing --alphabet/);
  }
  assert.deepEqual(fs.readdirSync(output), files);
  for (const file of files) assert.equal(fs.statSync(path.join(output, file)).mtimeMs, 1000);

  const poster = path.join(output, "meerkat_machine.html");
  const index = path.join(output, "index.html");
  fs.appendFileSync(poster, "\n");
  const changed = fs.readFileSync(poster);
  fs.unlinkSync(index);
  const drift = run(1, "--check-freshness");
  assert.match(drift.stderr, /--check-freshness: FRESHNESS drift detected/);
  assert.match(drift.stderr, /stale: .*meerkat_machine\.html/);
  assert.match(drift.stderr, /stale: .*index\.html/);
  assert.deepEqual(fs.readFileSync(poster), changed);
  assert.equal(fs.existsSync(index), false);
});
