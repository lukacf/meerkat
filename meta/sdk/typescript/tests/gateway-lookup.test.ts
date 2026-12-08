/**
 * Where a row looks for this tree's own built `rpc_gateway`.
 *
 * The rows run the lookup with both Cargo wrappers' cache root under a
 * temporary home, so each wrapper's lane is an empty place of the row's own:
 * a gateway is "built" there by writing an executable file where that
 * wrapper's build would put one. No row starts a gateway.
 */
import { it } from "node:test";
import type { TestContext } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { BUILD_COMMAND, findBuiltGateway, missingReason } from "./gateway-lookup.js";

const metaRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../../..");
const metasWrapper = join(metaRoot, "scripts", "repo-cargo");
const rootWrapper = resolve(metaRoot, "..", "scripts", "repo-cargo");

// What decides a wrapper's lane besides the home: a developer's or a CI
// job's own values must not move the row's lanes out of its temporary home.
const LANE_VARIABLES = [
  "CARGO_TARGET_DIR", "CARGO_HOME", "RUST_LANE_ID", "MEERKAT_AGENT_LANE", "CODEX_AGENT_ID",
  "GITHUB_ACTIONS", "GITHUB_JOB", "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT",
];

/** Both wrappers' cache root under a home of the row's own. */
function temporaryHome(t: TestContext): { root: string; env: NodeJS.ProcessEnv } {
  const root = mkdtempSync(join(tmpdir(), "meta-gateway-lookup-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const env: NodeJS.ProcessEnv = { ...process.env };
  for (const name of LANE_VARIABLES) delete env[name];
  // The repository's wrapper asks rustup for the pinned toolchain's version:
  // keep rustup reading the toolchains it has, not an empty home.
  env.RUSTUP_HOME = process.env.RUSTUP_HOME || join(homedir(), ".rustup");
  env.HOME = join(root, "home");
  env.XDG_CACHE_HOME = join(root, "cache");
  mkdirSync(env.HOME);
  return { root, env };
}

/** Where a build with `wrapper` puts the gateway, in the row's home. */
function laneGateway(wrapper: string, env: NodeJS.ProcessEnv): string {
  const printed = execFileSync(wrapper, ["--print-env"], {
    cwd: dirname(dirname(wrapper)), env, encoding: "utf8",
  });
  const target = printed
    .split(/\r?\n/)
    .find((line) => line.startsWith("CARGO_TARGET_DIR="))
    ?.slice("CARGO_TARGET_DIR=".length);
  assert.ok(target, printed);
  return join(target, "debug", "rpc_gateway");
}

function built(path: string): string {
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, "#!/bin/sh\nexit 0\n");
  chmodSync(path, 0o755);
  return path;
}

it("the two wrappers build into lanes of their own", (t) => {
  const { root, env } = temporaryHome(t);
  const metas = laneGateway(metasWrapper, env);
  const roots = laneGateway(rootWrapper, env);
  assert.notEqual(metas, roots);
  for (const lane of [metas, roots]) assert.ok(lane.startsWith(root), lane);
});

it("a gateway built with Meta's wrapper is found", (t) => {
  const { env } = temporaryHome(t);
  const gateway = built(laneGateway(metasWrapper, env));
  const found = findBuiltGateway(env);
  assert.deepEqual([found.path, found.source], [gateway, "Meta's wrapper"]);
});

it("a gateway built with the repository's wrapper is found", (t) => {
  const { env } = temporaryHome(t);
  const gateway = built(laneGateway(rootWrapper, env));
  const found = findBuiltGateway(env);
  assert.deepEqual([found.path, found.source], [gateway, "the repository's wrapper"]);
});

it("Meta's lane is looked at before the repository's", (t) => {
  const { env } = temporaryHome(t);
  const metas = built(laneGateway(metasWrapper, env));
  built(laneGateway(rootWrapper, env));
  assert.equal(findBuiltGateway(env).path, metas);
});

it("a lookup that finds nothing says where it looked and how to build a gateway", (t) => {
  const { env } = temporaryHome(t);
  const lanes = [laneGateway(metasWrapper, env), laneGateway(rootWrapper, env)];
  const nothing = findBuiltGateway(env);
  assert.equal(nothing.path, "");
  assert.deepEqual(nothing.lookedAt.map(([, path]) => path), lanes);
  const reason = missingReason(nothing);
  for (const lane of lanes) assert.ok(reason.includes(lane), reason);
  assert.ok(reason.includes(BUILD_COMMAND), reason);
});

/** A file where a build would put the gateway, without leave to run it. */
function unrunnable(path: string): string {
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, "not a program\n");
  chmodSync(path, 0o644);
  return path;
}

it("a file that cannot be run does not hide the other lane's gateway", (t) => {
  const { env } = temporaryHome(t);
  const blocked = unrunnable(laneGateway(metasWrapper, env));
  const gateway = built(laneGateway(rootWrapper, env));
  const found = findBuiltGateway(env);
  assert.deepEqual([found.path, found.source], [gateway, "the repository's wrapper"]);
  assert.deepEqual(found.lookedAt.map(([, path]) => path), [blocked, gateway]);
});

it("a lane whose only file cannot be run holds no gateway", (t) => {
  const { env } = temporaryHome(t);
  const blocked = unrunnable(laneGateway(metasWrapper, env));
  const absent = laneGateway(rootWrapper, env);
  const nothing = findBuiltGateway(env);
  assert.equal(nothing.path, "");
  const reason = missingReason(nothing);
  assert.ok(
    reason.includes(`there is no executable file at ${blocked} (Meta's wrapper) or ${absent} (the repository's wrapper)`),
    reason,
  );
});

it("with CARGO_TARGET_DIR set the one root is looked at once, under the variable's name", (t) => {
  // Both wrappers build into CARGO_TARGET_DIR when it is set, so a gateway
  // found there says nothing about which of them built it.
  const { root, env } = temporaryHome(t);
  env.CARGO_TARGET_DIR = join(root, "shared-target");
  const place = join(root, "shared-target", "debug", "rpc_gateway");
  const nothing = findBuiltGateway(env);
  assert.deepEqual(nothing.lookedAt, [["CARGO_TARGET_DIR", place]]);
  assert.ok(missingReason(nothing).includes(`there is no executable file at ${place} (CARGO_TARGET_DIR).`));
  const gateway = built(place);
  const found = findBuiltGateway(env);
  assert.deepEqual([found.path, found.source], [gateway, "CARGO_TARGET_DIR"]);
});
