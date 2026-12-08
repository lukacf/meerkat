/**
 * A mob's member hosts against a real gateway, through the TypeScript SDK.
 *
 * `mob-hosts.test.ts` pins the SDK's reading of the wire on a scripted
 * transport. These rows run the same calls through the shipping path,
 * TypeScript SDK -> rpc_gateway -> Meta -> the mob, on a mob that keeps
 * running: its agent holds the same session before and after.
 *
 * Two kinds of rows:
 *
 * - Rows that need the gateway only (META_RPC_GATEWAY_BIN names a built
 *   rpc_gateway). A bind to an address nothing listens on is refused and
 *   binds nothing; the mob then lists the host as `requested` and a revoke
 *   clears it. That is all three calls on a real gateway with no second
 *   process.
 * - Rows that need a member host (META_MEMBER_HOST_RKAT_BIN names an `rkat`
 *   built from this tree): a second real process, `rkat mob host`, whose
 *   binding descriptor the row reads from the file it wrote. A bind commits,
 *   the listing shows the host bound with what it declared, and a revoke
 *   ends the binding.
 *
 * No row makes a model call.
 *
 * What these rows do not show. A candidate launch's refusal: the SDK builder
 * starts no candidate launch, so that refusal is a row of the gateway's own
 * suite (`-32047`, `candidate_launch`) and of `mob-hosts.test.ts` (the SDK's
 * reading of it). A member placed on the bound host running a turn: the
 * member host would need a model.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { spawn, type ChildProcess } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  closeSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { Meta, RpcError } from "../src/index.js";
import type { MetaRuntime } from "../src/index.js";

const gatewayBin = process.env.META_RPC_GATEWAY_BIN;
const skip = !gatewayBin && "META_RPC_GATEWAY_BIN is not set";
// The member host of the two-process rows: an `rkat` built from this tree.
const rkatBin = process.env.META_MEMBER_HOST_RKAT_BIN;
const skipMemberHost =
  skip ||
  ((!rkatBin || !existsSync(rkatBin)) &&
    "META_MEMBER_HOST_RKAT_BIN names no rkat executable: the rows that bind a real member host need one built from this tree");

const MOB_ID = "mob-hosts-typescript";
const MOB_TOML = `[mob]
id = "${MOB_ID}"

[profiles.researcher]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.researcher.tools]
comms = true
`;

// A well-formed Ed25519 public key (the first test vector of RFC 8032), as a
// descriptor names a member host. Nothing here answers as that host.
const NO_HOSTS_KEY = "ed25519:11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=";
// The bootstrap token of the rows that reach no host.
const TOKEN = "mob-host-bootstrap-token-typescript-6c2f";

// The agents the host's configuration declares: one, `scout`.
const roster = {
  async roster() {
    return [
      {
        identity: "scout",
        profile: "researcher",
        addressability: "addressable",
        displayName: null,
        labels: {},
        context: null,
        additionalInstructions: [],
        runtimeModeOverride: "turn_driven",
      },
    ];
  },
};

/** Run `run` over a gateway on a state directory under `dir`. */
async function withGateway(dir: string, run: (runtime: MetaRuntime) => Promise<void>): Promise<void> {
  const mobToml = join(dir, "mob.toml");
  writeFileSync(mobToml, MOB_TOML);
  const runtime = await Meta.builder()
    .gateway(gatewayBin as string)
    .mob(mobToml)
    .persistentState(join(dir, "state"))
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    .rosterProvider(roster as any)
    .build();
  try {
    await runtime.waitIdentityBootstrap({ timeoutMs: 120_000 });
    await run(runtime);
  } finally {
    await runtime.shutdown();
  }
}

async function inScratch(run: (dir: string) => Promise<void>): Promise<void> {
  const dir = mkdtempSync(join(tmpdir(), "meta-mob-hosts-"));
  try {
    await run(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

/**
 * What says the mob's agent is the one the launch seated: its session, its
 * generation, its runtime id and its state.
 */
async function theAgentsBinding(runtime: MetaRuntime): Promise<unknown[]> {
  const status = await runtime.status("scout");
  assert.ok(status.sessionId, JSON.stringify(status));
  return [status.sessionId, status.generation, status.agentRuntimeId, status.lifecycleState];
}

/**
 * A loopback address nothing listens on: a port the kernel just gave out and
 * this process closed again.
 */
async function closedLoopbackAddress(): Promise<string> {
  const server = createServer();
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const address = server.address();
  assert.ok(address !== null && typeof address === "object");
  await new Promise<void>((resolve) => server.close(() => resolve()));
  return `tcp://127.0.0.1:${address.port}`;
}

async function descriptorOfNoHost(): Promise<Record<string, unknown>> {
  return {
    kind: "host",
    address: await closedLoopbackAddress(),
    identity: { kind: "ed25519_public_key", public_key: NO_HOSTS_KEY },
    bootstrap_token: TOKEN,
  };
}

/** The files under `root` whose bytes hold `needle`. */
function filesHolding(root: string, needle: string): string[] {
  const found: string[] = [];
  const pending = [root];
  while (pending.length > 0) {
    const dir = pending.pop() as string;
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const path = join(dir, entry.name);
      if (entry.isDirectory()) pending.push(path);
      else if (entry.isFile() && readFileSync(path).includes(needle)) found.push(path);
    }
  }
  return found;
}

async function refused(work: Promise<unknown>): Promise<RpcError> {
  try {
    await work;
  } catch (error) {
    assert.ok(error instanceof RpcError, String(error));
    return error;
  }
  throw new Error("expected a refusal");
}

/**
 * One `rkat mob host` process on a loopback port of the kernel's choosing,
 * with its realm, its identity and its descriptor under `home`.
 */
class MemberHost {
  readonly descriptorPath: string;
  private readonly log: string;
  private process: ChildProcess | null = null;
  private ended: number | NodeJS.Signals | null = null;

  constructor(private readonly home: string) {
    this.descriptorPath = join(home, "host-binding.json");
    this.log = join(home, "member-host.log");
  }

  start(): void {
    mkdirSync(this.home, { recursive: true });
    const environment: Record<string, string> = {};
    for (const [name, value] of Object.entries(process.env)) {
      if (value !== undefined && !name.endsWith("_API_KEY")) environment[name] = value;
    }
    environment.HOME = this.home;
    environment.XDG_CONFIG_HOME = join(this.home, "config");
    environment.XDG_STATE_HOME = join(this.home, "xdg-state");
    const log = openSync(this.log, "w");
    try {
      this.process = spawn(
        rkatBin as string,
        [
          "--state-root",
          join(this.home, "realms"),
          "--realm",
          "member-host-row",
          "--realm-backend",
          "sqlite",
          "mob",
          "host",
          "--listen-tcp",
          "127.0.0.1:0",
          "--identity-dir",
          join(this.home, "host-identity"),
          "--descriptor-out",
          this.descriptorPath,
        ],
        { cwd: this.home, env: environment, stdio: ["ignore", log, log] },
      );
    } finally {
      closeSync(log);
    }
    this.process.once("exit", (code, signal) => {
      this.ended = code ?? signal ?? 0;
    });
  }

  /**
   * The descriptor the host wrote, once it reads whole; with `otherThan`,
   * once it holds another bootstrap token (the host writes a new one after a
   * bind consumed the last).
   */
  async descriptor(otherThan?: string): Promise<Record<string, unknown>> {
    const deadline = Date.now() + 120_000;
    for (;;) {
      if (this.ended !== null) {
        throw new Error(
          `the member host ended (${this.ended}):\n${readFileSync(this.log, "utf8").slice(-4000)}`,
        );
      }
      let descriptor: unknown = null;
      try {
        descriptor = JSON.parse(readFileSync(this.descriptorPath, "utf8"));
      } catch {
        descriptor = null;
      }
      if (typeof descriptor === "object" && descriptor !== null) {
        const token = (descriptor as Record<string, unknown>).bootstrap_token;
        if (typeof token === "string" && token !== otherThan) {
          return descriptor as Record<string, unknown>;
        }
      }
      assert.ok(Date.now() < deadline, "the member host wrote no descriptor");
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
  }

  async stop(): Promise<void> {
    const child = this.process;
    if (child === null || this.ended !== null) return;
    const gone = new Promise<void>((resolve) => child.once("exit", () => resolve()));
    child.kill("SIGTERM");
    const forced = setTimeout(() => child.kill("SIGKILL"), 30_000);
    await gone;
    clearTimeout(forced);
  }
}

async function withMemberHost(home: string, run: (host: MemberHost) => Promise<void>): Promise<void> {
  const host = new MemberHost(home);
  host.start();
  try {
    await run(host);
  } finally {
    await host.stop();
  }
}

describe("a mob's member hosts on a real gateway", () => {
  it("a mob without hosts lists none", { skip }, async () => {
    await inScratch(async (dir) => {
      await withGateway(dir, async (runtime) => {
        assert.deepEqual(await runtime.mobHandle().hosts(), []);
      });
    });
  });

  it(
    "a bind that reaches no host leaves a requested host that a revoke clears",
    { skip },
    async () => {
      await inScratch(async (dir) => {
        await withGateway(dir, async (runtime) => {
          const mob = runtime.mobHandle();
          const before = await theAgentsBinding(runtime);

          const error = await refused(mob.bindHost(await descriptorOfNoHost()));
          assert.notEqual(error.code, -32601, "the gateway serves the method");
          assert.equal(String(error).includes(TOKEN), false);
          assert.equal(JSON.stringify(error.data ?? null).includes(TOKEN), false);

          const listed = await mob.hosts();
          assert.equal(listed.length, 1);
          const host = listed[0];
          assert.equal(host.bindPhase, "requested");
          assert.equal(host.bound, false);
          // Nothing was committed for the host, and nothing observed of it.
          assert.equal(host.endpoint, null);
          assert.equal(host.authorityEpoch, null);
          assert.equal(host.capabilities, null);
          assert.equal(host.materializedMemberCount, 0);
          assert.deepEqual(await theAgentsBinding(runtime), before);

          const revoked = await mob.revokeHost(host.hostId);
          assert.deepEqual(revoked, { hostId: host.hostId, releasedMembers: [] });
          assert.deepEqual(await mob.hosts(), []);
          assert.deepEqual(await theAgentsBinding(runtime), before);
        });
        // The gateway has stopped: nothing it stored holds the token.
        assert.deepEqual(filesHolding(join(dir, "state"), TOKEN), []);
      });
    },
  );

  it("a mob this gateway does not serve is refused before any bind", { skip }, async () => {
    // The calls reach the mob the handle names and no other: a handle for a
    // mob the gateway does not serve is refused typed, and the launch's own
    // mob is bound to nothing.
    await inScratch(async (dir) => {
      await withGateway(dir, async (runtime) => {
        const elsewhere = runtime.mob("a-mob-this-gateway-does-not-serve");
        for (const call of [
          elsewhere.hosts(),
          elsewhere.bindHost(await descriptorOfNoHost()),
          elsewhere.revokeHost("a-host"),
        ]) {
          const error = await refused(call);
          assert.equal(error.code, -32602);
          assert.equal(
            (error.data as Record<string, unknown>).kind,
            "foreign_mob_target",
            JSON.stringify(error.data),
          );
        }
        assert.deepEqual(await runtime.mobHandle().hosts(), []);
        // The handle of the launch's mob by its id is the same mob.
        assert.deepEqual(await runtime.mob(MOB_ID).hosts(), []);
      });
    });
  });

  it(
    "a member host is bound, listed and revoked on the running mob",
    { skip: skipMemberHost },
    async () => {
      await inScratch(async (dir) => {
        await withMemberHost(join(dir, "member-host"), async (host) => {
          const descriptor = await host.descriptor();
          // The host wrote its descriptor for its owner alone.
          assert.equal(statSync(host.descriptorPath).mode & 0o777, 0o600);
          const token = descriptor.bootstrap_token as string;

          await withGateway(dir, async (runtime) => {
            const mob = runtime.mobHandle();
            const before = await theAgentsBinding(runtime);
            assert.deepEqual(await mob.hosts(), []);

            const bound = await mob.bindHost(descriptor);
            assert.ok(bound.hostId);
            assert.ok(bound.capabilities.protocolMin <= bound.capabilities.protocolMax);
            assert.ok(bound.capabilities.engineVersion);
            assert.equal(JSON.stringify(bound).includes(token), false);

            const listed = await mob.hosts();
            assert.equal(listed.length, 1);
            assert.equal(listed[0].hostId, bound.hostId);
            assert.equal(listed[0].bindPhase, "bound");
            assert.equal(listed[0].bound, true);
            assert.equal(listed[0].endpoint, descriptor.address);
            assert.equal(listed[0].authorityEpoch, bound.authorityEpoch);
            assert.deepEqual(listed[0].capabilities, bound.capabilities);
            assert.equal(listed[0].materializedMemberCount, 0);
            // The mob was not recreated and its agent holds the same session.
            assert.deepEqual(await theAgentsBinding(runtime), before);

            // The bind consumed the host's token: the host wrote a new one.
            assert.notEqual((await host.descriptor(token)).bootstrap_token, token);

            const revoked = await mob.revokeHost(bound.hostId);
            assert.deepEqual(revoked, { hostId: bound.hostId, releasedMembers: [] });
            assert.deepEqual(await mob.hosts(), []);
            assert.deepEqual(await theAgentsBinding(runtime), before);
          });
          // The gateway has stopped: nothing it stored holds the token it was
          // given for the bind.
          assert.deepEqual(filesHolding(join(dir, "state"), token), []);
        });
      });
    },
  );

  it(
    "a revoked host binds again with its current descriptor",
    { skip: skipMemberHost },
    async () => {
      // A revoke ends the binding and nothing else: the same host, with the
      // descriptor it holds now, is bound to the same running mob again.
      await inScratch(async (dir) => {
        await withMemberHost(join(dir, "member-host"), async (host) => {
          const firstDescriptor = await host.descriptor();
          await withGateway(dir, async (runtime) => {
            const mob = runtime.mobHandle();
            const before = await theAgentsBinding(runtime);

            const first = await mob.bindHost(firstDescriptor);
            await mob.revokeHost(first.hostId);
            assert.deepEqual(await mob.hosts(), []);

            const current = await host.descriptor(firstDescriptor.bootstrap_token as string);
            const again = await mob.bindHost(current);
            // The same host: its id is its key, not a name of the binding.
            assert.equal(again.hostId, first.hostId);
            const listed = await mob.hosts();
            assert.equal(listed.length, 1);
            assert.equal(listed[0].hostId, first.hostId);
            assert.equal(listed[0].bound, true);

            await mob.revokeHost(again.hostId);
            assert.deepEqual(await mob.hosts(), []);
            assert.deepEqual(await theAgentsBinding(runtime), before);
          });
        });
      });
    },
  );
});
