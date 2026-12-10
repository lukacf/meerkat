#!/usr/bin/env node

// Runs the suite's test files (`npm test`) under a home of the run's own.
//
// A gateway writes under the home it is given: each session's comms key pair
// goes under the state home. A test file that starts a built gateway gives
// it homes of its own (tests/own-homes.ts). This runner gives every test
// process an empty temporary home in place of the caller's, as the gateway
// check does (scripts/productization.cjs), and fails when a test leaves
// anything in it. So a gateway that a test starts with its process's
// environment writes under the run's home and not under the caller's, and a
// file that starts one without homes of its own fails here.
//
// usage: node scripts/run-tests.cjs [flags of node --test] [test files]
// With no test file named, every tests/*.test.ts is run. The files found
// that way go after the caller's flags: node reads a flag only before the
// first file, and one that follows a file changes nothing and is not
// reported.

const { spawnSync } = require("node:child_process");
const { mkdtempSync, readdirSync, realpathSync, rmdirSync } = require("node:fs");
const { homedir, tmpdir } = require("node:os");
const { join, resolve } = require("node:path");

// The variables a process finds a home by, on every platform: the ones the
// run's home stands for, and the XDG homes, which fall under HOME when unset.
const STAND_FOR_HOME = ["HOME", "USERPROFILE", "LOCALAPPDATA", "APPDATA"];
const XDG_HOMES = ["XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME"];

const sdk = resolve(__dirname, "..");
const given = process.argv.slice(2);
const files = given.some((argument) => argument.endsWith(".test.ts"))
  ? []
  : readdirSync(join(sdk, "tests")).filter((name) => name.endsWith(".test.ts")).sort().map((name) => `tests/${name}`);

const home = mkdtempSync(join(realpathSync(tmpdir()), "meta-sdk-test-home-"));
const env = { ...process.env };
// The caller's homes, for the lookup of a built gateway: the Cargo wrappers
// it asks build under the caller's home, not under the run's
// (tests/own-homes.ts, asStarted).
const callers = {};
for (const name of [...STAND_FOR_HOME, ...XDG_HOMES]) {
  if (process.env[name] !== undefined) callers[name] = process.env[name];
}
env.META_SDK_TEST_HOMES = JSON.stringify({ run: home, callers });
// rustup's toolchains stay where the caller has them: a test that asks the
// repository's Cargo wrapper under a home of its own names them this way.
if (env.RUSTUP_HOME === undefined) env.RUSTUP_HOME = join(homedir(), ".rustup");
for (const name of XDG_HOMES) delete env[name];
for (const name of STAND_FOR_HOME) env[name] = home;

const output = spawnSync(process.execPath, [require.resolve("tsx/cli"), "--test", ...given, ...files], {
  cwd: sdk, env, stdio: "inherit",
});

let left = null;
try {
  rmdirSync(home);
} catch (error) {
  // Kept: the files in it say which test started a gateway with this home.
  if (error.code !== "ENOENT") left = error.code;
}
if (output.error) throw output.error;
if (left !== null) {
  console.error(
    `the tests left files in the run's home ${home} (${left}): a test file gives its gateway homes of its own`,
  );
}
process.exit(output.status === 0 && left !== null ? 1 : output.status ?? 1);
