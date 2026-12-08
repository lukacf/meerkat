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
 * the first `debug/rpc_gateway` that is a file, Meta's lane before the
 * repository's. The repository's wrapper is asked only when Meta's lane holds
 * no gateway: its `--print-env` creates its lane directory, Meta's creates
 * nothing.
 *
 * A lookup that finds nothing says every path it looked at and the command
 * that builds a gateway. `META_RPC_GATEWAY_BIN` is the caller's to read: the
 * rows of this suite that take a named gateway never look for a built one.
 */
import { execFileSync } from "node:child_process";
import { statSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const BUILD_COMMAND = "./scripts/repo-cargo build -p meerkat-meta --bin rpc_gateway";

const metaRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../../..");
// (whose lane a row says it is, the wrapper, the directory it is run in)
const WRAPPERS: ReadonlyArray<readonly [string, string, string]> = [
  ["Meta's wrapper", join(metaRoot, "scripts", "repo-cargo"), metaRoot],
  ["the repository's wrapper", resolve(metaRoot, "..", "scripts", "repo-cargo"), resolve(metaRoot, "..")],
];

export interface BuiltGateway {
  /** The built gateway, or "" where no lane holds one. */
  readonly path: string;
  /** The wrapper whose lane holds it, or "". */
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

function isFile(path: string): boolean {
  return statSync(path, { throwIfNoEntry: false })?.isFile() ?? false;
}

/** The gateway this tree built, Meta's lane before the repository's. */
export function findBuiltGateway(env: NodeJS.ProcessEnv = process.env): BuiltGateway {
  const lookedAt: Array<readonly [string, string]> = [];
  const unread: string[] = [];
  for (const [whose, wrapper, cwd] of WRAPPERS) {
    const root = targetRoot(wrapper, cwd, env);
    if (!root) {
      unread.push(whose);
      continue;
    }
    const candidate = join(root, "debug", "rpc_gateway");
    if (lookedAt.every(([, path]) => path !== candidate)) lookedAt.push([whose, candidate]);
    if (isFile(candidate)) return { path: candidate, source: whose, lookedAt, unread };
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
