/**
 * A mob's member hosts against a real gateway, through the TypeScript SDK.
 *
 * `mob-hosts.test.ts` pins the SDK's reading of the wire on a scripted
 * transport. These rows run the same calls through the shipping path,
 * TypeScript SDK -> rpc_gateway -> Meta -> the mob, on a mob that keeps
 * running: its roster and every agent's session are the same before and
 * after.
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
 *   ends the binding. A bind whose proof the host rejects, and one with a
 *   descriptor whose token was already used, bind nothing.
 *
 * The gateway of every row logs at `debug` into a file, and keeps its home
 * under the row's scratch directory: the rows that hand it a bootstrap token
 * then search its log and every file it wrote for the token.
 *
 * No row makes a model call.
 *
 * What these rows do not show. A candidate launch's refusal: the SDK builder
 * starts no candidate launch, so that refusal is a row of the gateway's own
 * suite (`-32047`, `candidate_launch`) and of `mob-hosts.test.ts` (the SDK's
 * reading of it). A member placed on the bound host running a turn: the
 * member host would need a model. A bind or a revoke whose outcome is not
 * known (the host stops answering after the request left): the mob's actor
 * stops for it, which no row here drives.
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
import { join, sep } from "node:path";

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
// The agents the host's configuration declares.
const AGENTS = ["clerk", "scout"] as const;

// A well-formed Ed25519 public key (the first test vector of RFC 8032), as a
// descriptor names a member host. Nothing here answers as that host.
const NO_HOSTS_KEY = "ed25519:11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=";
// The bootstrap token of the rows that reach no host, and the one a row
// offers a real host in place of its own.
const TOKEN = "mob-host-bootstrap-token-typescript-6c2f";
const NOT_THE_HOSTS_TOKEN = "mob-host-bootstrap-token-typescript-not-the-hosts-e37a";

const roster = {
  async roster() {
    return AGENTS.map((identity) => ({
      identity,
      profile: "researcher",
      addressability: "addressable",
      displayName: null,
      labels: {},
      context: null,
      additionalInstructions: [],
      runtimeModeOverride: "turn_driven",
    }));
  },
};

/**
 * Run `run` in a scratch directory. A gateway started while it runs keeps its
 * home under the directory and logs at `debug` into `gateway.log`, so that a
 * row can search everything the gateway wrote.
 */
async function inScratch(run: (dir: string) => Promise<void>): Promise<void> {
  const dir = mkdtempSync(join(tmpdir(), "meta-mob-hosts-"));
  const home = join(dir, "gateway-home");
  const environment: Record<string, string> = {
    HOME: home,
    XDG_CONFIG_HOME: join(home, "config"),
    XDG_STATE_HOME: join(home, "state"),
    XDG_DATA_HOME: join(home, "data"),
    XDG_CACHE_HOME: join(home, "cache"),
    META_GATEWAY_STDERR_FILE: join(dir, "gateway.log"),
    RUST_LOG: "debug",
  };
  const kept = new Map<string, string | undefined>();
  for (const [name, value] of Object.entries(environment)) {
    kept.set(name, process.env[name]);
    if (name !== "META_GATEWAY_STDERR_FILE" && name !== "RUST_LOG") {
      mkdirSync(value, { recursive: true });
    }
    process.env[name] = value;
  }
  try {
    await run(dir);
  } finally {
    for (const [name, value] of kept) {
      if (value === undefined) delete process.env[name];
      else process.env[name] = value;
    }
    rmSync(dir, { recursive: true, force: true });
  }
}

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

/**
 * What says the mob is the one the launch built and that nothing of it was
 * built again: its roster as the mob lists it, and for every agent its
 * session, its generation, its runtime id and its state.
 */
async function theMobAsItStands(runtime: MetaRuntime): Promise<unknown> {
  const members = (await runtime.mobHandle().listMembers())
    .map((member) => [member.agentIdentity, member.role, member.state, [...member.wiredTo].sort()])
    .sort((left, right) => String(left[0]).localeCompare(String(right[0])));
  const bindings: unknown[][] = [];
  for (const identity of AGENTS) {
    const status = await runtime.status(identity);
    assert.ok(status.sessionId, JSON.stringify(status));
    bindings.push([
      identity,
      status.sessionId,
      status.generation,
      status.agentRuntimeId,
      status.lifecycleState,
    ]);
  }
  assert.equal(new Set(bindings.map((binding) => binding[1])).size, AGENTS.length);
  return { members, bindings };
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

/**
 * The files under `root` whose bytes hold `needle`, every file of every
 * directory, leaving out the tree `outside`.
 */
function filesHolding(root: string, needle: string, outside?: string): string[] {
  const found: string[] = [];
  const pending = [root];
  while (pending.length > 0) {
    const dir = pending.pop() as string;
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const path = join(dir, entry.name);
      if (outside !== undefined && (path === outside || path.startsWith(outside + sep))) continue;
      if (entry.isDirectory()) pending.push(path);
      else if (entry.isFile() && readFileSync(path).includes(needle)) found.push(path);
    }
  }
  return found.sort();
}

/**
 * After the gateway has stopped: `token` is in no line of the gateway's log
 * (it logged at `debug`) and in no file under the row's scratch directory,
 * which holds the gateway's state directory and its home. The member host's
 * own directory is left out: the host keeps its own token.
 */
function theGatewayWroteNothingOf(dir: string, token: string, memberHost?: string): void {
  const log = join(dir, "gateway.log");
  assert.ok(existsSync(log) && statSync(log).size > 0, "the gateway logged into its file");
  assert.ok(statSync(join(dir, "state")).isDirectory());
  assert.deepEqual(filesHolding(dir, token, memberHost), []);
}

/** Everything `holder` holds, as text: its own properties, whatever their kind. */
function held(holder: object): string {
  const seen = new Set<unknown>();
  const walk = (value: unknown, depth: number): string => {
    if (typeof value === "string") return value;
    if (value instanceof Uint8Array) return Buffer.from(value).toString("latin1");
    if (typeof value !== "object" || value === null || seen.has(value) || depth > 8) return "";
    seen.add(value);
    return Reflect.ownKeys(value)
      .map((key) => {
        let member: unknown;
        try {
          member = (value as Record<PropertyKey, unknown>)[key];
        } catch {
          return String(key);
        }
        return `${String(key)}\n${walk(member, depth + 1)}`;
      })
      .join("\n");
  };
  return walk(holder, 0);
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

  constructor(readonly home: string) {
    this.descriptorPath = join(home, "host-binding.json");
    this.log = join(home, "member-host.log");
  }

  start(): void {
    mkdirSync(this.home, { recursive: true });
    const environment: Record<string, string> = {};
    for (const [name, value] of Object.entries(process.env)) {
      if (
        value !== undefined &&
        !name.endsWith("_API_KEY") &&
        name !== "RUST_LOG" &&
        name !== "META_GATEWAY_STDERR_FILE"
      ) {
        environment[name] = value;
      }
    }
    environment.HOME = this.home;
    environment.XDG_CONFIG_HOME = join(this.home, "config");
    environment.XDG_STATE_HOME = join(this.home, "xdg-state");
    environment.XDG_DATA_HOME = join(this.home, "xdg-data");
    environment.XDG_CACHE_HOME = join(this.home, "xdg-cache");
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
          const before = await theMobAsItStands(runtime);

          const error = await refused(mob.bindHost(await descriptorOfNoHost()));
          // The mob's own refusal of a host it could not reach, as Meerkat's
          // RPC answers it: invalid params, with the mob's message.
          assert.equal(error.code, -32602, String(error));
          assert.equal(String(error).includes(TOKEN), false);
          assert.equal(held(error).includes(TOKEN), false);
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
          assert.deepEqual(await theMobAsItStands(runtime), before);

          const revoked = await mob.revokeHost(host.hostId);
          assert.deepEqual(revoked, { hostId: host.hostId, releasedMembers: [] });
          assert.deepEqual(await mob.hosts(), []);
          assert.deepEqual(await theMobAsItStands(runtime), before);

          // A host the mob does not track is the mob's refusal too.
          const unknown = await refused(mob.revokeHost(host.hostId));
          assert.equal(unknown.code, -32602, String(unknown));
          assert.deepEqual(await theMobAsItStands(runtime), before);
        });
        theGatewayWroteNothingOf(dir, TOKEN);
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
          const given = JSON.parse(JSON.stringify(descriptor)) as Record<string, unknown>;
          let currentToken = "";

          await withGateway(dir, async (runtime) => {
            const mob = runtime.mobHandle();
            const before = await theMobAsItStands(runtime);
            assert.deepEqual(await mob.hosts(), []);

            const bound = await mob.bindHost(descriptor);
            assert.ok(bound.hostId);
            assert.ok(bound.capabilities.protocolMin <= bound.capabilities.protocolMax);
            assert.ok(bound.capabilities.engineVersion);
            // The SDK kept nothing of the descriptor and changed nothing in
            // the caller's object.
            assert.equal(JSON.stringify(bound).includes(token), false);
            assert.equal(held(mob).includes(token), false);
            assert.equal(held(runtime).includes(token), false);
            assert.deepEqual(descriptor, given);

            const listed = await mob.hosts();
            assert.equal(listed.length, 1);
            assert.equal(listed[0].hostId, bound.hostId);
            assert.equal(listed[0].bindPhase, "bound");
            assert.equal(listed[0].bound, true);
            assert.equal(listed[0].endpoint, descriptor.address);
            assert.equal(listed[0].authorityEpoch, bound.authorityEpoch);
            assert.deepEqual(listed[0].capabilities, bound.capabilities);
            assert.equal(listed[0].materializedMemberCount, 0);
            // The mob was not recreated: its roster and every agent's
            // session are what they were.
            assert.deepEqual(await theMobAsItStands(runtime), before);

            // The bind consumed the host's token: the host wrote a new one.
            const current = await host.descriptor(token);
            currentToken = current.bootstrap_token as string;
            assert.notEqual(currentToken, token);
            // Binding the bound host again, with the descriptor it holds
            // now, answers the same binding.
            assert.deepEqual(await mob.bindHost(current), bound);
            assert.deepEqual(
              (await mob.hosts()).map((entry) => entry.hostId),
              [bound.hostId],
            );
            assert.deepEqual(await theMobAsItStands(runtime), before);

            const revoked = await mob.revokeHost(bound.hostId);
            assert.deepEqual(revoked, { hostId: bound.hostId, releasedMembers: [] });
            assert.deepEqual(await mob.hosts(), []);
            assert.deepEqual(await theMobAsItStands(runtime), before);
          });
          // The gateway has stopped: nothing it logged or stored holds a
          // token it was given for a bind.
          for (const used of [token, currentToken]) {
            theGatewayWroteNothingOf(dir, used, host.home);
          }
        });
      });
    },
  );

  it(
    "a bind whose proof the host rejects binds nothing",
    { skip: skipMemberHost },
    async () => {
      // A descriptor that names a real host and holds a token that is not
      // the host's: the host rejects the proof made from it. The mob's
      // refusal comes through as Meerkat's RPC answers it, nothing is bound,
      // and the host's own token is still good for a bind.
      await inScratch(async (dir) => {
        await withMemberHost(join(dir, "member-host"), async (host) => {
          const descriptor = await host.descriptor();
          const hostsToken = descriptor.bootstrap_token as string;
          const forged = { ...descriptor, bootstrap_token: NOT_THE_HOSTS_TOKEN };

          await withGateway(dir, async (runtime) => {
            const mob = runtime.mobHandle();
            const before = await theMobAsItStands(runtime);

            const error = await refused(mob.bindHost(forged));
            assert.equal(error.code, -32602, String(error));
            for (const token of [NOT_THE_HOSTS_TOKEN, hostsToken]) {
              assert.equal(String(error).includes(token), false);
              assert.equal(held(error).includes(token), false);
            }

            const requested = await mob.hosts();
            assert.equal(requested.length, 1);
            assert.equal(requested[0].bindPhase, "requested");
            assert.equal(requested[0].endpoint, null);
            assert.deepEqual(await theMobAsItStands(runtime), before);
            await mob.revokeHost(requested[0].hostId);
            assert.deepEqual(await mob.hosts(), []);

            // The rejected bind used nothing up: the host's descriptor is
            // the one it wrote, and it binds.
            assert.deepEqual(await host.descriptor(), descriptor);
            const bound = await mob.bindHost(descriptor);
            assert.equal(bound.hostId, requested[0].hostId);
            await mob.revokeHost(bound.hostId);
            assert.deepEqual(await mob.hosts(), []);
            assert.deepEqual(await theMobAsItStands(runtime), before);
          });
          for (const token of [NOT_THE_HOSTS_TOKEN, hostsToken]) {
            theGatewayWroteNothingOf(dir, token, host.home);
          }
        });
      });
    },
  );

  it(
    "a revoked host binds again with its current descriptor only",
    { skip: skipMemberHost },
    async () => {
      // A revoke ends the binding and nothing else: the same host is bound to
      // the same running mob again with the descriptor it holds now, and not
      // with the one whose token the first bind used.
      await inScratch(async (dir) => {
        await withMemberHost(join(dir, "member-host"), async (host) => {
          const firstDescriptor = await host.descriptor();
          const firstToken = firstDescriptor.bootstrap_token as string;
          await withGateway(dir, async (runtime) => {
            const mob = runtime.mobHandle();
            const before = await theMobAsItStands(runtime);

            const first = await mob.bindHost(firstDescriptor);
            await mob.revokeHost(first.hostId);
            assert.deepEqual(await mob.hosts(), []);

            // The first descriptor's token was used: it binds nothing.
            const spent = await refused(mob.bindHost(firstDescriptor));
            assert.equal(spent.code, -32602, String(spent));
            assert.equal(String(spent).includes(firstToken), false);
            const requested = await mob.hosts();
            assert.equal(requested.length, 1);
            assert.equal(requested[0].hostId, first.hostId);
            assert.equal(requested[0].bindPhase, "requested");
            await mob.revokeHost(first.hostId);
            assert.deepEqual(await mob.hosts(), []);

            const current = await host.descriptor(firstToken);
            const again = await mob.bindHost(current);
            // The same host: its id is its key, not a name of the binding.
            assert.equal(again.hostId, first.hostId);
            const listed = await mob.hosts();
            assert.equal(listed.length, 1);
            assert.equal(listed[0].hostId, first.hostId);
            assert.equal(listed[0].bound, true);

            await mob.revokeHost(again.hostId);
            assert.deepEqual(await mob.hosts(), []);
            assert.deepEqual(await theMobAsItStands(runtime), before);
          });
        });
      });
    },
  );
});
