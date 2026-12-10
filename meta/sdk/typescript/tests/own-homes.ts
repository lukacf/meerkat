/**
 * Homes of its own for a built gateway that a test row starts.
 *
 * A gateway process takes the test process's environment when its transport
 * is built. Left as it is, that environment gives the gateway the caller's
 * home, and a gateway writes there: each session's comms key pair goes under
 * the state home. `enterOwnHomes` makes the environment an allow list first:
 * the names below, passed on when set, and `HOME` with the four XDG homes as
 * directories under a directory of the row. No provider key reaches the
 * gateway, whatever its name.
 *
 * Call it before the row builds its runtime, and call what it returns once
 * the runtime is shut down, before the row removes its directory.
 */

import { mkdirSync } from "node:fs";
import { join } from "node:path";

// The names a gateway process gets from this process when they are set.
const PASSED_ON = ["PATH", "LANG", "LC_ALL", "LC_CTYPE", "TMPDIR", "META_GATEWAY_STDERR", "META_GATEWAY_STDERR_FILE"];
const OWN_HOMES = ["HOME", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME"];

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
