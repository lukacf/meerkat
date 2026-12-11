/**
 * A finish-by written and read through the TypeScript SDK and a real gateway.
 *
 * `workgraph-finish-by.test.ts` and `runtime.test.ts` pin the SDK's finish-by
 * helpers on a scripted transport. These rows run the same calls through the
 * shipping path, TypeScript SDK -> rpc_gateway -> Meta, so the SDK's encoding
 * and the gateway's reading of it cannot drift apart unnoticed.
 *
 * They run when META_RPC_GATEWAY_BIN names a built rpc_gateway, and make no
 * model call: no member is built and nothing is sent. Unset, they are
 * skipped with that reason. Set to a value that names no executable file,
 * each row fails naming the variable and the path, before anything is
 * launched.
 *
 * A finish-by is a target instant kept with the item. It gates nothing: an
 * item with one in the past is created, read and claimed like any other.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { accessSync, constants, mkdtempSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { Meta } from "../src/index.js";
import type { MobHandle } from "../src/index.js";

import { enterOwnHomes } from "./own-homes.js";

const gatewayBin = process.env.META_RPC_GATEWAY_BIN;
const skip = !gatewayBin && "META_RPC_GATEWAY_BIN is not set";

const MOB_TOML = `[mob]
id = "sdk-finish-by-typescript"

[profiles.worker]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true
workgraph = true
`;

const FUTURE = "2031-02-03T04:05:06Z";
const LATER = "2032-03-04T05:06:07Z";
const PAST = "2020-01-02T03:04:05Z";

const instant = (value: string | null | undefined): number | null =>
  typeof value === "string" ? Date.parse(value) : null;

/**
 * `path` when it names an executable file. Otherwise the row fails here,
 * naming the variable and the path, and not later inside the SDK's launch
 * with an error that names neither.
 */
function executableGateway(path: string): string {
  let executable = false;
  try {
    executable = statSync(path).isFile();
    accessSync(path, constants.X_OK);
  } catch {
    executable = false;
  }
  assert.ok(executable, `META_RPC_GATEWAY_BIN names no executable file: ${path}`);
  return path;
}

/** One launch on `dir`'s state directory; the directory is the caller's. */
async function launched(dir: string, run: (mob: MobHandle) => Promise<void>): Promise<void> {
  const gateway = executableGateway(gatewayBin as string);
  const mobToml = join(dir, "mob.toml");
  writeFileSync(mobToml, MOB_TOML);
  const runtime = await Meta.builder()
    .gateway(gateway)
    .mob(mobToml)
    .persistentState(join(dir, "state"))
    .workgraph(true)
    .build();
  try {
    await run(runtime.mobHandle());
  } finally {
    await runtime.shutdown();
  }
}

async function withStateDir(run: (dir: string) => Promise<void>): Promise<void> {
  const dir = mkdtempSync(join(tmpdir(), "meta-finish-by-"));
  // A gateway takes this process's environment when it is launched. It gets
  // homes under the row's directory, so that it writes nothing under the
  // caller's home.
  const leaveOwnHomes = enterOwnHomes(dir);
  try {
    await run(dir);
  } finally {
    leaveOwnHomes();
    rmSync(dir, { recursive: true, force: true });
  }
}

describe("finish-by on a real gateway", () => {
  it("a gateway value that names no executable file fails by name", () => {
    const missing = join(tmpdir(), "meta-finish-by-no-such-gateway", "rpc_gateway");
    assert.throws(
      () => executableGateway(missing),
      (error: unknown) =>
        error instanceof Error &&
        error.message.includes("META_RPC_GATEWAY_BIN") &&
        error.message.includes(missing),
    );
    // A directory is a file that exists and is no executable file.
    assert.throws(
      () => executableGateway(tmpdir()),
      (error: unknown) => error instanceof Error && error.message.includes(tmpdir()),
    );
  });

  it("is created, read, set and cleared", { skip }, async () => {
    await withStateDir((dir) =>
      launched(dir, async (mob) => {
        const created = await mob.workgraphCreate("ship the report", { finishBy: FUTURE });
        assert.equal(instant(created.finishBy), instant(FUTURE), JSON.stringify(created));
        const read = await mob.workgraphGet(created.id);
        assert.equal(instant(read.finishBy), instant(FUTURE));

        const moved = await mob.workgraphUpdate(created.id, read.revision, {
          finishBy: { op: "set", value: LATER },
        });
        assert.equal(instant(moved.finishBy), instant(LATER), JSON.stringify(moved));
        assert.equal(instant((await mob.workgraphGet(created.id)).finishBy), instant(LATER));

        // An update that does not name the finish-by keeps it.
        const renamed = await mob.workgraphUpdate(created.id, moved.revision, { title: "ship it" });
        assert.equal(instant(renamed.finishBy), instant(LATER), JSON.stringify(renamed));

        const cleared = await mob.workgraphUpdate(created.id, renamed.revision, {
          finishBy: { op: "clear" },
        });
        assert.equal(cleared.finishBy ?? null, null, JSON.stringify(cleared));
        assert.equal((await mob.workgraphGet(created.id)).finishBy ?? null, null);

        const plain = await mob.workgraphCreate("no target");
        assert.equal(plain.finishBy ?? null, null, JSON.stringify(plain));
      }),
    );
  });

  it("holds back neither the create nor a claim when it has passed", { skip }, async () => {
    await withStateDir((dir) =>
      launched(dir, async (mob) => {
        const item = await mob.workgraphCreate("already late", { finishBy: PAST });
        assert.equal(instant(item.finishBy), instant(PAST), JSON.stringify(item));
        const claimed = await mob.workgraphClaim(item.id, item.revision, {
          kind: "principal",
          id: "sdk-finish-by-claimer",
        });
        assert.ok(claimed.claim, JSON.stringify(claimed));
        assert.equal(instant(claimed.finishBy), instant(PAST), JSON.stringify(claimed));
      }),
    );
  });

  it("reads the same after a restart on the same state directory", { skip }, async () => {
    await withStateDir(async (dir) => {
      let id = "";
      let stored: string | null | undefined;
      let revision = -1;
      await launched(dir, async (mob) => {
        const item = await mob.workgraphCreate("kept across a restart", { finishBy: FUTURE });
        const read = await mob.workgraphGet(item.id);
        assert.equal(instant(read.finishBy), instant(FUTURE));
        id = item.id;
        stored = read.finishBy;
        revision = read.revision;
      });
      await launched(dir, async (mob) => {
        const again = await mob.workgraphGet(id);
        assert.equal(again.finishBy, stored, JSON.stringify(again));
        assert.equal(again.revision, revision, JSON.stringify(again));
      });
    });
  });
});
