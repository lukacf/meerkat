/**
 * Where a row that looks for this tree's own built `rpc_gateway` finds it.
 *
 * Two Cargo wrappers build this tree, and each keeps a target root of its own:
 *
 * - Meta's wrapper, `meta/scripts/repo-cargo` (what `make -C meta` runs);
 * - the repository's wrapper, `scripts/repo-cargo` at the checkout's root
 *   (what `./scripts/repo-cargo build -p meerkat-meta --bin rpc_gateway` runs
 *   there, and what CI builds with).
 *
 * The lookup asks each wrapper for its target root (`--print-env`) and takes
 * the first `debug/rpc_gateway` that can be run, Meta's lane before the
 * repository's. A file there that cannot be run is no gateway: the lookup
 * goes on to the other lane. The repository's wrapper is asked only when
 * Meta's lane holds no gateway: its `--print-env` creates its lane directory
 * and a directory of toolchain shims, Meta's creates nothing. With
 * `CARGO_TARGET_DIR` set both wrappers build into that one root: it is looked
 * at once, and a gateway found there is said to be under it, not built with
 * either wrapper.
 *
 * A lookup that finds nothing says every path it looked at and the command
 * that builds a gateway. `META_RPC_GATEWAY_BIN` is the caller's to read: the
 * rows of this suite that take a named gateway never look for a built one.
 *
 * `npm test` runs its test processes under a temporary home, and a wrapper
 * asked under that home would name a root in it. A lookup that is given no
 * environment reads this process's with the caller's homes put back
 * (`asStarted` in own-homes.ts).
 */
import { execFileSync } from "node:child_process";
import { accessSync, constants, statSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { asStarted } from "./own-homes.js";

export const BUILD_COMMAND = "./scripts/repo-cargo build -p meerkat-meta --bin rpc_gateway";
/** Both wrappers build into this root when the caller sets it. */
const SHARED_ROOT = "CARGO_TARGET_DIR";

const metaRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../../..");
// (whose lane a row says it is, the wrapper, the directory it is run in)
const WRAPPERS: ReadonlyArray<readonly [string, string, string]> = [
  ["Meta's wrapper", join(metaRoot, "scripts", "repo-cargo"), metaRoot],
  ["the repository's wrapper", resolve(metaRoot, "..", "scripts", "repo-cargo"), resolve(metaRoot, "..")],
];

export interface BuiltGateway {
  /** The built gateway, a file that can be run, or "" where no lane holds one. */
  readonly path: string;
  /** The wrapper whose lane holds it, `CARGO_TARGET_DIR` when the caller set that root, or "". */
  readonly source: string;
  /** Every place the lookup examined, in order: [whose, path]. */
  readonly lookedAt: ReadonlyArray<readonly [string, string]>;
  /** The wrappers whose environment could not be read. */
  readonly unread: ReadonlyArray<string>;
}

function targetRoot(wrapper: string, cwd: string, env: NodeJS.ProcessEnv): string {
  let printed: string;
  try {
    printed = execFileSync(wrapper, ["--print-env"], {
      cwd, env, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"], timeout: 120_000,
    });
  } catch {
    return "";
  }
  return printed
    .split(/\r?\n/)
    .find((line) => line.startsWith("CARGO_TARGET_DIR="))
    ?.slice("CARGO_TARGET_DIR=".length)
    .trim() ?? "";
}

function canBeRun(path: string): boolean {
  if (!(statSync(path, { throwIfNoEntry: false })?.isFile() ?? false)) return false;
  try {
    accessSync(path, constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

/**
 * The gateway this tree built, Meta's lane before the repository's: the first
 * `debug/rpc_gateway` that can be run.
 */
export function findBuiltGateway(env: NodeJS.ProcessEnv = asStarted(process.env)): BuiltGateway {
  // A root the caller set is one place, whichever wrapper names it first.
  const shared = Boolean(env[SHARED_ROOT]);
  const lookedAt: Array<readonly [string, string]> = [];
  const unread: string[] = [];
  for (const [whose, wrapper, cwd] of WRAPPERS) {
    const root = targetRoot(wrapper, cwd, env);
    if (!root) {
      unread.push(whose);
      continue;
    }
    const place = shared ? SHARED_ROOT : whose;
    const candidate = join(root, "debug", "rpc_gateway");
    if (lookedAt.every(([, path]) => path !== candidate)) lookedAt.push([place, candidate]);
    if (canBeRun(candidate)) return { path: candidate, source: place, lookedAt, unread };
    if (shared) break;
  }
  return { path: "", source: "", lookedAt, unread };
}

/** Why there is no built gateway: what was looked at, and how to build one. */
export function missingReason(lookup: BuiltGateway): string {
  const parts = ["no built rpc_gateway: META_RPC_GATEWAY_BIN is not set"];
  if (lookup.lookedAt.length > 0) {
    const places = lookup.lookedAt.map(([whose, path]) => `${path} (${whose})`).join(" or ");
    parts.push(`and there is no executable file at ${places}`);
  }
  for (const whose of lookup.unread) {
    parts.push(`and the build root of ${whose} could not be read (repo-cargo --print-env)`);
  }
  return `${parts.join(", ")}. Build one from the repository's root with: ${BUILD_COMMAND}`;
}
