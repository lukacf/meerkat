/**
 * Homes of its own for a built gateway that a test row starts.
 *
 * A gateway process takes the test process's environment when its transport
 * is built. Left as it is, that environment gives the gateway the caller's
 * home, and a gateway writes there: each session's comms key pair goes under
 * the state home. `enterOwnHomes` makes the environment an allow list first:
 * the names below, passed on when set, and every platform's homes as
 * directories under a directory of the row. A gateway keeps the key pairs
 * under `XDG_STATE_HOME`, or else `HOME`, on Linux, under `HOME` on macOS and
 * under `LOCALAPPDATA` on Windows. No provider key reaches the gateway,
 * whatever its name.
 *
 * Call it before the row builds its runtime, and call what it returns once
 * the runtime is shut down, before the row removes its directory.
 */

import { mkdirSync } from "node:fs";
import { join } from "node:path";

// The names a gateway process gets from this process when they are set.
const PASSED_ON = [
  "PATH", "SystemRoot", "LANG", "LC_ALL", "LC_CTYPE", "TMPDIR", "META_GATEWAY_STDERR", "META_GATEWAY_STDERR_FILE",
];
// The variables a process finds a home by, on every platform.
const OWN_HOMES = [
  "HOME", "USERPROFILE", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME",
  "LOCALAPPDATA", "APPDATA",
];

/**
 * Makes this process's environment the allow list with homes under `dir`,
 * and returns the call that puts the environment back as it was.
 */
export function enterOwnHomes(dir: string): () => void {
  const before = { ...process.env };
  for (const name of Object.keys(process.env)) {
    if (!PASSED_ON.includes(name)) delete process.env[name];
  }
  for (const name of OWN_HOMES) {
    const home = join(dir, name.toLowerCase());
    mkdirSync(home, { recursive: true });
    process.env[name] = home;
  }
  return () => {
    for (const name of Object.keys(process.env)) delete process.env[name];
    Object.assign(process.env, before);
  };
}

/**
 * `env` with the homes that the runner of `npm test` set put back to the
 * caller's.
 *
 * That runner (scripts/run-tests.cjs) gives every test process an empty
 * temporary home in place of the caller's, and says in `META_SDK_TEST_HOMES`
 * which home that is and which homes the caller had. The lookup of a built
 * gateway asks the Cargo wrappers where they build, and their answer depends
 * on the home: it asks them under the caller's. A home a row set itself is
 * kept. Outside that runner `env` is returned as it is.
 */
export function asStarted(env: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  const told = env.META_SDK_TEST_HOMES;
  if (told === undefined) return env;
  const { run, callers } = JSON.parse(told) as { run: string; callers: Record<string, string> };
  const started: NodeJS.ProcessEnv = { ...env };
  for (const name of OWN_HOMES) {
    // The runner's own value is its home, or nothing for an XDG home.
    if (started[name] !== undefined && started[name] !== run) continue;
    if (callers[name] === undefined) delete started[name];
    else started[name] = callers[name];
  }
  return started;
}
