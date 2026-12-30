/**
 * A mob's member hosts against a real gateway, through the TypeScript SDK.
 *
 * `mob-hosts.test.ts` pins the SDK's reading of the wire on a scripted
 * transport. These rows run the same calls through the shipping path,
 * TypeScript SDK -> rpc_gateway -> Meta -> the mob, on a mob that keeps
 * running: its roster and every agent's session are the same before and
 * after.
 *
 * Five kinds of rows:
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
 *   descriptor whose token was already used, bind nothing. The other rows
 *   are what an application meets when a host or a bind is not as it
 *   expected: a host another mob holds, a host that takes a bind or a revoke
 *   and does not answer, a bound host that is down when it is revoked, and a
 *   gateway that starts again on the state a bind and a revoke left.
 * - Rows that place an agent on the member host (the last `describe`): the
 *   host's configuration declares an agent on the bound host, the agent is
 *   built there, the mob lists it, and a message to it runs its turn on the
 *   member host. One of them has no skill and is built with the gateway's
 *   base prompt. One runs under a host that composes an agent customizer:
 *   the customizer is asked for the placed agent and is told its placement,
 *   the tool it registers is offered to the local agent, and the placed
 *   agent is built without it. One runs with agent memory on: the local
 *   agent's turn is given the `memory` tool and its protocol, and the placed
 *   agent is built without either.
 * - Rows that offer a placed agent a work order (the `describe` after it):
 *   the gateway keeps a WorkGraph, the placed agent's profile gives its
 *   placed agents the order tools in the mob definition, and the member host
 *   is started with `--member-work-orders`. The host offers the placed agent
 *   an order, the agent's own turn accepts it, and the host reads the order
 *   accepted. A placed agent whose profile does not make that choice is
 *   offered no order tool, and a member host started without its option is
 *   given no agent of such a profile.
 * - Rows that wire a placed agent to an agent the gateway itself runs (the
 *   `describe` after that): the host's topology provider names the wire and
 *   `reconcileEdges` applies it. The gateway's agent of such a wire stays
 *   built: a retire of it, which is taken while the agent has no such wire,
 *   is refused while the wire stands, and an agent at rest is built by the
 *   wiring. The wire goes with the placed agent: once the roster names the
 *   placed agent no longer and is reconciled, the placed agent is retired,
 *   the wire is gone, and a retire of the gateway's agent is taken again.
 *   A wire the topology names no longer is not taken away by a gateway that
 *   names no address for its own agents: the wiring call reports the failed
 *   unwire on that edge and is not complete, and a gateway that is started
 *   again in that state comes up, with the wire and the same report.
 *   The wire is committed and delivers in neither direction: the gateway
 *   names no address at which a member host reaches the gateway's own
 *   agents.
 *
 * The gateway of every row logs at `debug` into a file, and keeps its home
 * under the row's scratch directory: the rows that hand it a bootstrap token
 * then search its log and every file it wrote for the token.
 *
 * No row calls a model provider. The rows that place an agent need a model
 * in both processes, and run them on a stand-in: a chat-completions endpoint
 * of this file on a loopback port, reached over the self-hosted route with
 * no credential. It answers with fixed text, and with one tool call where a
 * row tells an agent to accept a work order, to list its peers or to send a
 * peer a message.
 *
 * What these rows do not show. A candidate launch's refusal: the SDK builder
 * starts no candidate launch, so that refusal is a row of the gateway's own
 * suite (`-32047`, `candidate_launch`) and of `mob-hosts.test.ts` (the SDK's
 * reading of it). A revoke of a host that holds a placed agent: the released
 * members of a revoke are read in `mob-hosts.test.ts` only.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { spawn, spawnSync, type ChildProcess } from "node:child_process";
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
import { createServer as createHttpServer } from "node:http";
import type { Server as HttpServer } from "node:http";
import { connect, createServer } from "node:net";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join, sep } from "node:path";

import {
  Meta,
  MobHostOutcomeUncertainError,
  RpcError,
  WORK_ORDER_REFUSED_CODE,
  WorkOrderRefusedError,
  workOrderAssign,
} from "../src/index.js";
import type {
  AgentCustomizer,
  MetaRuntime,
  ReconcileEdgesReport,
  TopologyProvider,
} from "../src/index.js";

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

/**
 * Run `run` over a gateway on a state directory under `dir`.
 *
 * With `shutdownOutcome` the gateway's shutdown is not thrown: what it threw,
 * or `null`, is pushed to the array. A row that stops the mob's actor on
 * purpose uses it, since a gateway whose mob stopped does not complete its
 * own shutdown.
 */
async function withGateway(
  dir: string,
  run: (runtime: MetaRuntime) => Promise<void>,
  shutdownOutcome?: unknown[],
): Promise<void> {
  mkdirSync(dir, { recursive: true });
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
    if (shutdownOutcome === undefined) {
      await runtime.shutdown();
    } else {
      try {
        await runtime.shutdown();
        shutdownOutcome.push(null);
      } catch (error) {
        shutdownOutcome.push(error);
      }
    }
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
 * this process closed again. Nothing holds the port after that close: node's
 * net has no socket that is bound and does not listen, which is what the
 * Python rows hold for an address that refuses a dial.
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
 * One `rkat mob host` process with its realm, its identity and its
 * descriptor under `home`. It listens on a loopback port of the kernel's
 * choosing, or at `address` (`tcp://host:port`) when one is given, which it
 * then also advertises, so that a row can stop it and start it again at the
 * same address. With `memberWorkOrders` it is started with
 * `--member-work-orders`: it declares that the agents placed on it may act on
 * work orders, and builds them with the order tools they were given.
 */
class MemberHost {
  readonly descriptorPath: string;
  private readonly log: string;
  private process: ChildProcess | null = null;
  private ended: number | NodeJS.Signals | null = null;

  constructor(
    readonly home: string,
    private readonly address?: string,
    private readonly memberWorkOrders = false,
  ) {
    this.descriptorPath = join(home, "host-binding.json");
    this.log = join(home, "member-host.log");
  }

  /**
   * The host's own environment: this process's, without any provider key,
   * with every home under the host's directory.
   */
  private environment(): Record<string, string> {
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
    return environment;
  }

  /** The arguments that name the host's realm. */
  private realm(): string[] {
    return [
      "--state-root",
      join(this.home, "realms"),
      "--realm",
      "member-host-row",
      "--realm-backend",
      "sqlite",
    ];
  }

  /**
   * Give the host's realm `configToml` as its configuration, before the host
   * starts: an agent built on the host is built from the host's own
   * configuration, its model route included.
   */
  setConfig(configToml: string): void {
    const environment = this.environment();
    const config = join(this.home, "host-config.toml");
    writeFileSync(config, configToml);
    const log = openSync(this.log, "a");
    try {
      const done = spawnSync(rkatBin as string, [...this.realm(), "config", "set", config], {
        cwd: this.home,
        env: environment,
        stdio: ["ignore", log, log],
        timeout: 120_000,
      });
      assert.equal(done.status, 0, `rkat config set ended with ${done.status ?? done.signal}`);
    } finally {
      closeSync(log);
    }
  }

  start(): void {
    const environment = this.environment();
    const where =
      this.address === undefined
        ? ["--listen-tcp", "127.0.0.1:0"]
        : ["--listen-tcp", this.address.replace(/^tcp:\/\//, ""), "--advertise-tcp", this.address];
    this.ended = null;
    const log = openSync(this.log, "a");
    try {
      const child = spawn(
        rkatBin as string,
        [
          ...this.realm(),
          "mob",
          "host",
          ...where,
          "--identity-dir",
          join(this.home, "host-identity"),
          "--descriptor-out",
          this.descriptorPath,
          ...(this.memberWorkOrders ? ["--member-work-orders"] : []),
        ],
        { cwd: this.home, env: environment, stdio: ["ignore", log, log] },
      );
      this.process = child;
      child.once("exit", (code, signal) => {
        if (this.process === child) this.ended = code ?? signal ?? 0;
      });
    } finally {
      closeSync(log);
    }
  }

  /** Send `signal` to the running host. */
  signal(signal: NodeJS.Signals): void {
    assert.ok(this.process !== null && this.ended === null, "the member host runs");
    this.process.kill(signal);
  }

  /** The descriptor file as it is, also of a host that was stopped. */
  lastDescriptor(): Record<string, unknown> {
    return JSON.parse(readFileSync(this.descriptorPath, "utf8")) as Record<string, unknown>;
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

  /**
   * Start the stopped host again and resolve the descriptor it then wrote,
   * once the host serves. A host mints a bootstrap token at every start, so
   * a descriptor with another token than the one the host left is this
   * start's; and the host serves once its address takes a connection. Which
   * of the two comes first is the host's own order, so the row waits for
   * both: a request sent before the later one could reach a host that does
   * not answer yet, or no host at all.
   */
  async startAgain(): Promise<Record<string, unknown>> {
    const left = this.lastDescriptor().bootstrap_token;
    assert.equal(typeof left, "string");
    this.start();
    const descriptor = await this.descriptor(left as string);
    const address = String(descriptor.address);
    const target = address.replace(/^tcp:\/\//, "");
    const name = target.slice(0, target.lastIndexOf(":"));
    const port = Number(target.slice(target.lastIndexOf(":") + 1));
    const deadline = Date.now() + 60_000;
    for (;;) {
      // Connect and close: the host drops a connection that sends nothing.
      const accepted = await new Promise<boolean>((resolve) => {
        const socket = connect({ host: name, port });
        const ended = (answer: boolean) => {
          socket.destroy();
          resolve(answer);
        };
        socket.setTimeout(1_000, () => ended(false));
        socket.once("connect", () => ended(true));
        socket.once("error", () => ended(false));
      });
      if (accepted) return descriptor;
      assert.ok(Date.now() < deadline, `nothing listens at ${address}`);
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

async function withMemberHost(
  home: string,
  run: (host: MemberHost) => Promise<void>,
  address?: string,
): Promise<void> {
  const host = new MemberHost(home, address);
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

          const descriptor = await descriptorOfNoHost();
          const error = await refused(mob.bindHost(descriptor));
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
          // The mob's own answer for a host it could not reach, as Meerkat's
          // RPC gives it: the host-unavailable code, and the host named in
          // the data. Nothing was sent to the host.
          assert.equal(error.code, -32026, String(error));
          assert.deepEqual(error.data, { host: host.hostId });
          assert.deepEqual(await theMobAsItStands(runtime), before);

          // Nothing is left unfinished: the same bind is refused the same way
          // again, and the mob still tracks one host.
          const again = await refused(mob.bindHost(descriptor));
          assert.equal(again.code, -32026, String(again));
          assert.deepEqual(again.data, { host: host.hostId });
          assert.deepEqual(
            (await mob.hosts()).map((entry) => entry.hostId),
            [host.hostId],
          );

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
        const descriptor = await descriptorOfNoHost();
        // Each call is made when its refusal is awaited: a call started ahead
        // of its turn would be refused with nothing waiting for it yet.
        for (const call of [
          () => elsewhere.hosts(),
          () => elsewhere.bindHost(descriptor),
          () => elsewhere.revokeHost("a-host"),
        ]) {
          const error = await refused(call());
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

  it(
    "a bound host is still bound when the gateway starts again",
    { skip: skipMemberHost },
    async () => {
      // A binding is the mob's durable state, not the process's: a gateway
      // started again on the same state directory lists the host bound, as
      // the bind answered it, and a revoke then ends the binding.
      await inScratch(async (dir) => {
        await withMemberHost(join(dir, "member-host"), async (host) => {
          const descriptor = await host.descriptor();
          let hostId = "";
          let authorityEpoch: number | null = null;
          await withGateway(dir, async (runtime) => {
            const bound = await runtime.mobHandle().bindHost(descriptor);
            hostId = bound.hostId;
            authorityEpoch = bound.authorityEpoch;
          });

          await withGateway(dir, async (runtime) => {
            const mob = runtime.mobHandle();
            const listed = await mob.hosts();
            assert.equal(listed.length, 1);
            assert.equal(listed[0].hostId, hostId);
            assert.equal(listed[0].bound, true);
            assert.equal(listed[0].endpoint, descriptor.address);
            assert.equal(listed[0].authorityEpoch, authorityEpoch);
            assert.deepEqual(
              (await mob.listMembers()).map((member) => member.agentIdentity).sort(),
              [...AGENTS].sort(),
            );
            await mob.revokeHost(hostId);
            assert.deepEqual(await mob.hosts(), []);
          });
        });
      });
    },
  );

  it(
    "a host bound again after a revoke is bound when the gateway starts again",
    { skip: skipMemberHost },
    async () => {
      // A revoke and a second bind are the mob's durable state too: a gateway
      // started again on that state directory serves the mob, with its
      // agents, and lists the host bound by its second binding.
      await inScratch(async (dir) => {
        await withMemberHost(join(dir, "member-host"), async (host) => {
          const firstDescriptor = await host.descriptor();
          const firstToken = firstDescriptor.bootstrap_token as string;
          let hostId = "";
          let address: unknown = null;
          await withGateway(dir, async (runtime) => {
            const mob = runtime.mobHandle();
            const first = await mob.bindHost(firstDescriptor);
            hostId = first.hostId;
            await mob.revokeHost(first.hostId);
            const current = await host.descriptor(firstToken);
            address = current.address;
            const again = await mob.bindHost(current);
            assert.equal(again.hostId, first.hostId);
            const bound = await mob.hosts();
            assert.equal(bound.length, 1);
            assert.equal(bound[0].bound, true);
          });

          await withGateway(dir, async (runtime) => {
            const mob = runtime.mobHandle();
            const listed = await mob.hosts();
            assert.equal(listed.length, 1);
            assert.equal(listed[0].hostId, hostId);
            assert.equal(listed[0].bound, true);
            assert.equal(listed[0].endpoint, address);
            assert.deepEqual(
              (await mob.listMembers()).map((member) => member.agentIdentity).sort(),
              [...AGENTS].sort(),
            );
            await mob.revokeHost(hostId);
            assert.deepEqual(await mob.hosts(), []);
          });
        });
      });
    },
  );

  it(
    "a host another mob holds is refused and the mob keeps running",
    { skip: skipMemberHost },
    async () => {
      // A member host is bound for a mob id by one supervisor. While another
      // gateway's mob of the same id holds it, a bind is the host's refusal:
      // the mob keeps running and lists the host as `requested`. After the
      // other mob revoked, the same bind is refused once more, with the
      // host's stale fence answer, because the entry still names the binding
      // the host has since ended; a revoke clears the entry and the bind
      // then commits.
      await inScratch(async (dir) => {
        await withMemberHost(join(dir, "member-host"), async (host) => {
          const first = await host.descriptor();
          const firstToken = first.bootstrap_token as string;
          await withGateway(join(dir, "other-gateway"), async (other) => {
            const held = await other.mobHandle().bindHost(first);
            const current = await host.descriptor(firstToken);
            const currentToken = current.bootstrap_token as string;

            await withGateway(dir, async (runtime) => {
              const mob = runtime.mobHandle();
              const before = await theMobAsItStands(runtime);

              const elsewhere = await refused(mob.bindHost(current));
              assert.equal(elsewhere.code, -32602, String(elsewhere));
              assert.equal(elsewhere.data ?? null, null);
              assert.equal(String(elsewhere).includes("AlreadyBound"), true, String(elsewhere));
              assert.equal(elsewhere instanceof MobHostOutcomeUncertainError, false);
              assert.equal(String(elsewhere).includes(currentToken), false);
              const requested = await mob.hosts();
              assert.equal(requested.length, 1);
              assert.equal(requested[0].hostId, held.hostId);
              assert.equal(requested[0].bindPhase, "requested");
              assert.equal(requested[0].endpoint, null);
              assert.deepEqual(await theMobAsItStands(runtime), before);
              // The other mob's binding is untouched.
              const theirs = await other.mobHandle().hosts();
              assert.equal(theirs.length, 1);
              assert.equal(theirs[0].hostId, held.hostId);
              assert.equal(theirs[0].bound, true);

              await other.mobHandle().revokeHost(held.hostId);
              const stale = await refused(mob.bindHost(await host.descriptor()));
              assert.equal(stale.code, -32028, String(stale));
              assert.deepEqual(stale.data, {});
              assert.equal(String(stale).includes("StaleFence"), true, String(stale));
              assert.equal(stale instanceof MobHostOutcomeUncertainError, false);
              assert.deepEqual(await theMobAsItStands(runtime), before);

              await mob.revokeHost(held.hostId);
              assert.deepEqual(await mob.hosts(), []);
              const bound = await mob.bindHost(await host.descriptor());
              assert.equal(bound.hostId, held.hostId);
              const listed = await mob.hosts();
              assert.equal(listed.length, 1);
              assert.equal(listed[0].bound, true);
              await mob.revokeHost(bound.hostId);
              assert.deepEqual(await mob.hosts(), []);
              assert.deepEqual(await theMobAsItStands(runtime), before);
            });
          });
        });
      });
    },
  );

  it(
    "a bind the host takes and does not answer has an outcome that is not known",
    { skip: skipMemberHost },
    async () => {
      // The host's address takes the bind and no answer comes: the outcome is
      // not known. The SDK throws `MobHostOutcomeUncertainError`, which says
      // that the mob's actor stopped, and the mob takes no more work in that
      // process. After the gateway is started again the unfinished bind is
      // still there, a revoke of it is refused, and a bind of the same host
      // at the same address, with the descriptor the host holds now, settles
      // it: here the host took the first bind, and answers that binding.
      await inScratch(async (dir) => {
        await withMemberHost(join(dir, "member-host"), async (host) => {
          const descriptor = await host.descriptor();
          const token = descriptor.bootstrap_token as string;
          const shutdown: unknown[] = [];
          let hostId = "";
          try {
            await withGateway(
              dir,
              async (runtime) => {
                const mob = runtime.mobHandle();
                // The host's address still takes connections; the host
                // itself reads nothing until it is continued.
                host.signal("SIGSTOP");
                const unknown = await refused(mob.bindHost(descriptor));
                assert.ok(unknown instanceof MobHostOutcomeUncertainError, String(unknown));
                assert.equal(unknown.code, -32602);
                assert.equal(unknown.command, "bind_host");
                assert.equal(unknown.actorStopped, true);
                assert.equal(String(unknown).includes(token), false);
                assert.equal(JSON.stringify(unknown.data).includes(token), false);

                // The listing and the roster still answer; the mob's actor
                // does not.
                const requested = await mob.hosts();
                assert.equal(requested.length, 1);
                assert.equal(requested[0].bindPhase, "requested");
                assert.equal(unknown.hostId, requested[0].hostId);
                hostId = requested[0].hostId;
                assert.deepEqual(
                  (await mob.listMembers()).map((member) => member.agentIdentity).sort(),
                  [...AGENTS].sort(),
                );
                const stopped = await refused(runtime.send("scout", "say one word"));
                assert.equal(stopped.code, -32603, String(stopped));
                const closed = await refused(mob.revokeHost(hostId));
                assert.equal(closed instanceof MobHostOutcomeUncertainError, false);
              },
              shutdown,
            );
          } finally {
            host.signal("SIGCONT");
          }
          // A gateway whose mob stopped does not complete its own shutdown.
          assert.equal(shutdown.length, 1);
          assert.notEqual(shutdown[0], null);

          // The host ran again and took the bind: it wrote a new descriptor.
          const current = await host.descriptor(token);
          assert.equal(current.address, descriptor.address);
          await withGateway(dir, async (runtime) => {
            const mob = runtime.mobHandle();
            const requested = await mob.hosts();
            assert.equal(requested.length, 1);
            assert.equal(requested[0].hostId, hostId);
            assert.equal(requested[0].bindPhase, "requested");
            const unfinished = await refused(mob.revokeHost(hostId));
            assert.equal(unfinished.code, -32602, String(unfinished));
            assert.equal(unfinished instanceof MobHostOutcomeUncertainError, false);

            const bound = await mob.bindHost(current);
            assert.equal(bound.hostId, hostId);
            const listed = await mob.hosts();
            assert.equal(listed.length, 1);
            assert.equal(listed[0].bound, true);
            assert.equal(listed[0].endpoint, descriptor.address);
            assert.deepEqual(
              (await mob.listMembers()).map((member) => member.agentIdentity).sort(),
              [...AGENTS].sort(),
            );
            await mob.revokeHost(hostId);
            assert.deepEqual(await mob.hosts(), []);
          });
        });
      });
    },
  );

  it(
    "a revoke of a host that is down is refused and the host stays bound",
    { skip: skipMemberHost },
    async () => {
      // A revoke needs the host's answer. While the host is down the revoke
      // is refused with the mob's host-unavailable answer: nothing was sent,
      // the host stays bound and the mob keeps running. The revoke is then
      // still owed, so a bind of that host is refused. Once the host serves
      // at its address again, the same revoke ends the binding.
      await inScratch(async (dir) => {
        const address = await closedLoopbackAddress();
        await withMemberHost(
          join(dir, "member-host"),
          async (host) => {
            const descriptor = await host.descriptor();
            assert.equal(descriptor.address, address);
            await withGateway(dir, async (runtime) => {
              const mob = runtime.mobHandle();
              const before = await theMobAsItStands(runtime);
              const bound = await mob.bindHost(descriptor);

              await host.stop();
              const down = await refused(mob.revokeHost(bound.hostId));
              assert.equal(down.code, -32026, String(down));
              assert.deepEqual(down.data, { host: bound.hostId });
              assert.equal(down instanceof MobHostOutcomeUncertainError, false);
              let listed = await mob.hosts();
              assert.equal(listed.length, 1);
              assert.equal(listed[0].hostId, bound.hostId);
              assert.equal(listed[0].bound, true);
              assert.deepEqual(await theMobAsItStands(runtime), before);

              const owed = await refused(mob.bindHost(host.lastDescriptor()));
              assert.equal(owed.code, -32602, String(owed));
              assert.equal(owed instanceof MobHostOutcomeUncertainError, false);
              listed = await mob.hosts();
              assert.equal(listed.length, 1);
              assert.equal(listed[0].bound, true);
              assert.deepEqual(await theMobAsItStands(runtime), before);

              await host.startAgain();
              const revoked = await mob.revokeHost(bound.hostId);
              assert.equal(revoked.hostId, bound.hostId);
              assert.deepEqual(revoked.releasedMembers, []);
              assert.deepEqual(await mob.hosts(), []);
              assert.deepEqual(await theMobAsItStands(runtime), before);
            });
          },
          address,
        );
      });
    },
  );

  it(
    "a bind to a wrong address reaches no host and the right descriptor then binds",
    { skip: skipMemberHost },
    async () => {
      // A real host's descriptor with an address nothing listens on: the bind
      // reaches no host, and the mob says so and keeps running. The refused
      // bind leaves nothing unfinished: a gateway started again lists no
      // host. It also used no token: the host's descriptor is still the one
      // it wrote, and it binds, in the process that was just refused.
      await inScratch(async (dir) => {
        await withMemberHost(join(dir, "member-host"), async (host) => {
          const descriptor = await host.descriptor();
          const wrong = { ...descriptor, address: await closedLoopbackAddress() };
          await withGateway(dir, async (runtime) => {
            const mob = runtime.mobHandle();
            const unreachable = await refused(mob.bindHost(wrong));
            const requested = await mob.hosts();
            assert.equal(requested.length, 1);
            assert.equal(requested[0].bindPhase, "requested");
            assert.equal(unreachable.code, -32026, String(unreachable));
            assert.deepEqual(unreachable.data, { host: requested[0].hostId });
          });

          await withGateway(dir, async (runtime) => {
            const mob = runtime.mobHandle();
            assert.deepEqual(await mob.hosts(), []);
            const unreachable = await refused(mob.bindHost(wrong));
            assert.equal(unreachable.code, -32026, String(unreachable));
            const requested = await mob.hosts();
            assert.equal(requested.length, 1);
            assert.equal(requested[0].bindPhase, "requested");

            assert.deepEqual(await host.descriptor(), descriptor);
            const bound = await mob.bindHost(descriptor);
            assert.equal(bound.hostId, requested[0].hostId);
            const listed = await mob.hosts();
            assert.equal(listed.length, 1);
            assert.equal(listed[0].bound, true);
            assert.equal(listed[0].endpoint, descriptor.address);
            await mob.revokeHost(bound.hostId);
            assert.deepEqual(await mob.hosts(), []);
          });
        });
      });
    },
  );

  it(
    "a revoke that is owed is still owed when the gateway starts again",
    { skip: skipMemberHost },
    async () => {
      // A revoke refused because the host was down is owed. A gateway started
      // again on that state while the host is still down lists the host
      // bound, its mob runs, and the revoke is as owed as it was: a bind of
      // the host is refused, and the same revoke is refused for the same
      // reason.
      await inScratch(async (dir) => {
        const address = await closedLoopbackAddress();
        await withMemberHost(
          join(dir, "member-host"),
          async (host) => {
            const descriptor = await host.descriptor();
            let hostId = "";
            await withGateway(dir, async (runtime) => {
              const mob = runtime.mobHandle();
              const bound = await mob.bindHost(descriptor);
              hostId = bound.hostId;
              await host.stop();
              const down = await refused(mob.revokeHost(hostId));
              assert.equal(down.code, -32026, String(down));
            });

            await withGateway(dir, async (runtime) => {
              const mob = runtime.mobHandle();
              let listed = await mob.hosts();
              assert.equal(listed.length, 1);
              assert.equal(listed[0].hostId, hostId);
              assert.equal(listed[0].bound, true);
              assert.deepEqual(
                (await mob.listMembers()).map((member) => member.agentIdentity).sort(),
                [...AGENTS].sort(),
              );

              const owed = await refused(mob.bindHost(host.lastDescriptor()));
              assert.equal(owed.code, -32602, String(owed));
              assert.equal(owed instanceof MobHostOutcomeUncertainError, false);

              const down = await refused(mob.revokeHost(hostId));
              assert.equal(down.code, -32026, String(down));
              assert.deepEqual(down.data, { host: hostId });
              assert.equal(down instanceof MobHostOutcomeUncertainError, false);
              listed = await mob.hosts();
              assert.equal(listed.length, 1);
              assert.equal(listed[0].hostId, hostId);
              assert.equal(listed[0].bound, true);
            });
          },
          address,
        );
      });
    },
  );

  it(
    "a gateway started again sends an owed revoke once the host is back",
    { skip: skipMemberHost },
    async () => {
      // A revoke refused because the host was down is owed. A gateway started
      // again on that state still lists the host bound while it is down, and
      // the mob runs. A gateway started when the host serves again sends the
      // owed revoke itself: the binding ends with no revoke from the caller,
      // and the host can be bound again.
      await inScratch(async (dir) => {
        const address = await closedLoopbackAddress();
        await withMemberHost(
          join(dir, "member-host"),
          async (host) => {
            const descriptor = await host.descriptor();
            let hostId = "";
            await withGateway(dir, async (runtime) => {
              const mob = runtime.mobHandle();
              const bound = await mob.bindHost(descriptor);
              hostId = bound.hostId;
              await host.stop();
              const down = await refused(mob.revokeHost(hostId));
              assert.equal(down.code, -32026, String(down));
            });

            await withGateway(dir, async (runtime) => {
              const mob = runtime.mobHandle();
              const listed = await mob.hosts();
              assert.equal(listed.length, 1);
              assert.equal(listed[0].hostId, hostId);
              assert.equal(listed[0].bound, true);
              assert.deepEqual(
                (await mob.listMembers()).map((member) => member.agentIdentity).sort(),
                [...AGENTS].sort(),
              );
            });

            // The host is started while no gateway runs: a gateway that owes
            // a revoke tries it again by itself, and such a try is not to
            // reach the host's address before the host answers there.
            await host.startAgain();
            await withGateway(dir, async (runtime) => {
              const mob = runtime.mobHandle();
              const deadline = Date.now() + 150_000;
              while ((await mob.hosts()).length > 0) {
                assert.ok(Date.now() < deadline, "the owed revoke did not go through");
                await new Promise((resolve) => setTimeout(resolve, 1000));
              }

              const again = await mob.bindHost(await host.descriptor());
              assert.equal(again.hostId, hostId);
              await mob.revokeHost(again.hostId);
              assert.deepEqual(await mob.hosts(), []);
            });
          },
          address,
        );
      });
    },
  );

  it(
    "a revoke the host takes and does not answer is settled when the gateway starts again",
    { skip: skipMemberHost },
    async () => {
      // A bound host's address takes the revoke and no answer comes: the
      // outcome is not known, the SDK throws `MobHostOutcomeUncertainError`
      // for the revoke, and the mob's actor has stopped. The host is still
      // listed as bound: nothing says the binding ended. A gateway started
      // again settles the revoke itself, with no revoke from the caller, and
      // the host can then be bound again.
      await inScratch(async (dir) => {
        await withMemberHost(join(dir, "member-host"), async (host) => {
          const descriptor = await host.descriptor();
          const shutdown: unknown[] = [];
          let hostId = "";
          try {
            await withGateway(
              dir,
              async (runtime) => {
                const mob = runtime.mobHandle();
                const bound = await mob.bindHost(descriptor);
                hostId = bound.hostId;

                host.signal("SIGSTOP");
                const unknown = await refused(mob.revokeHost(hostId));
                assert.ok(unknown instanceof MobHostOutcomeUncertainError, String(unknown));
                assert.equal(unknown.code, -32602);
                assert.equal(unknown.command, "revoke_host");
                assert.equal(unknown.hostId, hostId);
                assert.equal(unknown.actorStopped, true);

                const listed = await mob.hosts();
                assert.equal(listed.length, 1);
                assert.equal(listed[0].hostId, hostId);
                assert.equal(listed[0].bound, true);
                const stopped = await refused(runtime.send("scout", "say one word"));
                assert.equal(stopped.code, -32603, String(stopped));
              },
              shutdown,
            );
          } finally {
            host.signal("SIGCONT");
          }
          assert.equal(shutdown.length, 1);
          assert.notEqual(shutdown[0], null);

          await withGateway(dir, async (runtime) => {
            const mob = runtime.mobHandle();
            const deadline = Date.now() + 150_000;
            while ((await mob.hosts()).length > 0) {
              assert.ok(Date.now() < deadline, "the revoke was not settled");
              await new Promise((resolve) => setTimeout(resolve, 1000));
            }
            assert.deepEqual(
              (await mob.listMembers()).map((member) => member.agentIdentity).sort(),
              [...AGENTS].sort(),
            );

            const again = await mob.bindHost(await host.descriptor());
            assert.equal(again.hostId, hostId);
            const listed = await mob.hosts();
            assert.equal(listed.length, 1);
            assert.equal(listed[0].bound, true);
            await mob.revokeHost(again.hostId);
            assert.deepEqual(await mob.hosts(), []);
          });
        });
      });
    },
  );
});

// -- an agent placed on a bound member host ----------------------------------
//
// These rows build an agent on the member host, so both processes need a
// model: the self-hosted route with no credential, against a chat-completions
// endpoint of this file. The gateway is given the route as its configuration;
// the member host's realm is given the same route (`rkat config set`) before
// the host starts, since an agent built on a host is built from that host's
// own configuration.

const PLACED_MODEL = "mob-hosts-row-fake";
const PLACED = "outpost";
const LOCAL = "clerk";
const LOCAL_OPERATOR = "steward";

/**
 * The mob of the placed rows: one profile on the self-hosted route. With
 * `skill` the profile has a skill of its own; without, an agent built
 * elsewhere needs the gateway's base system prompt. With `memory` the
 * profile's memory switch is on. With `operator` the mob has a second
 * profile, `operator`, that gives its agents the mob tools.
 */
function placedMobToml(skill: boolean, memory = false, operator = false): string {
  const operatorProfile = operator
    ? `
[profiles.operator]
model = "${PLACED_MODEL}"
provider = "self_hosted"
self_hosted_server_id = "local"
external_addressable = true
runtime_mode = "turn_driven"
${skill ? 'skills = ["post"]\n' : ""}
[profiles.operator.tools]
comms = true
mob = true
`
    : "";
  return `[mob]
id = "${MOB_ID}"

[skills.post]
source = "inline"
content = "You keep an outpost. Answer in one word."

[profiles.researcher]
model = "${PLACED_MODEL}"
provider = "self_hosted"
self_hosted_server_id = "local"
external_addressable = true
runtime_mode = "turn_driven"
${skill ? 'skills = ["post"]\n' : ""}
[profiles.researcher.tools]
comms = true
${memory ? "memory = true\n" : ""}${operatorProfile}`;
}

/** The profile of the agent the work order rows place. */
const KEEPER = "keeper";

/** The order tools a placed agent is given, and no other tool of the WorkGraph. */
const ORDER_TOOLS = [
  "workgraph_order_accept",
  "workgraph_order_decline",
  "workgraph_order_get",
  "workgraph_order_pending",
] as const;

/**
 * The line of a profile's tool table that gives the profile's placed agents
 * the work order tools. The one place these rows state that choice.
 */
const PLACED_WORK_ORDERS = "placed_work_orders = true\n";

/**
 * The mob of the work order rows: the local agent's profile, and the profile
 * of the agent the rows place, which gives its placed agents the order tools
 * when `given`.
 */
function orderMobToml(given: boolean): string {
  const profile = `model = "${PLACED_MODEL}"
provider = "self_hosted"
self_hosted_server_id = "local"
external_addressable = true
runtime_mode = "turn_driven"
skills = ["post"]
`;
  return `[mob]
id = "${MOB_ID}"

[skills.post]
source = "inline"
content = "You keep an outpost. Answer in one word."

[profiles.researcher]
${profile}
[profiles.researcher.tools]
comms = true

[profiles.${KEEPER}]
${profile}
[profiles.${KEEPER}.tools]
comms = true
${given ? PLACED_WORK_ORDERS : ""}`;
}

/**
 * The host's exchange declaration of the work order rows: one row whose
 * acceptor is the placed agent. Applying it pins the agent's seat, and an
 * offer to a member is admitted only for a pinned seat.
 */
const ORDER_EXCHANGE = `[work_order_exchange]
revision = 1

[[work_order_exchange.pair]]
id = "desk-to-outpost"
offerer_mob = "front-desk"
offerer_members = ["clerk"]
acceptor_mob = "${MOB_ID}"
acceptor_member = "${PLACED}"
`;

/** The configuration that reaches the stand-in model: the self-hosted route, no credential. */
function standInConfigToml(baseUrl: string): string {
  return `[self_hosted]
default_model = "${PLACED_MODEL}"

[self_hosted.servers.local]
transport = "openai_compatible"
base_url = "${baseUrl}"
api_style = "chat_completions"

[self_hosted.models.${PLACED_MODEL}]
server = "local"
remote_model = "${PLACED_MODEL}"

[realm.global]
default_binding = "local"

[realm.global.backend.local]
provider = "self_hosted"
backend_kind = "self_hosted"
server = "local"

[realm.global.auth.local_auth]
provider = "self_hosted"
auth_method = "none"
source = { kind = "platform_default" }

[realm.global.binding.local]
backend_profile = "local"
auth_profile = "local_auth"
`;
}

/** The model request of one turn: its messages, as text, and the names of the tools it offers. */
interface TurnRequest {
  text: string;
  tools: string[];
}

/**
 * What a row tells an agent on the stand-in model to do with an order tool:
 * `PENDING-ORDERS key=..`, `GET-ORDER id=.. key=..` and
 * `ACCEPT-ORDER id=.. version=.. key=..`. The key names the one call.
 */
const ORDER_CALL =
  /(PENDING-ORDERS|GET-ORDER|ACCEPT-ORDER)(?: id=([A-Za-z0-9_:.-]+))?(?: version=(\d+))? key=([a-z0-9-]+)/g;

/**
 * What a row tells an agent on the stand-in model to do with its comms
 * tools: `LIST-PEERS key=..` and `SEND-PEER peer_id=.. body=.. key=..`. The
 * key names the one call.
 */
const PEER_CALL =
  /(LIST-PEERS|SEND-PEER)(?: peer_id=([0-9a-f-]+))?(?: body=([a-z0-9-]+))? key=([a-z0-9-]+)/g;

/**
 * A chat-completions endpoint on a loopback port that answers every request
 * with fixed text and keeps, of every request, the messages, as text, and
 * the names of the tools it offers.
 *
 * One answer is a tool call: a request whose messages end in one of the
 * three order commands, and which offers that command's tool, is answered,
 * once for each key, with a call of it under the call id `call-<key>`:
 * `workgraph_order_pending`, `workgraph_order_get` with the order's id, or
 * `workgraph_order_accept` with the id, the version and the key. The two
 * comms commands are answered the same way: `peers`, or `send_message` with
 * the peer's id and the body. The request that carries the call's result is
 * answered with the fixed text again, which ends the turn.
 */
class StandInModel {
  readonly requests: TurnRequest[] = [];
  /** The keys of the calls the model made already. */
  private readonly called = new Set<string>();

  private constructor(private readonly server: HttpServer) {}

  /** The tool call that answers a request, when its last order command is a new one. */
  private orderCall(request: TurnRequest): Record<string, unknown> | null {
    const told = [...request.text.matchAll(ORDER_CALL)];
    if (told.length === 0) return null;
    const [, command, orderId, version, key] = told[told.length - 1];
    const [name, args]: [string, Record<string, unknown>] =
      command === "PENDING-ORDERS"
        ? ["workgraph_order_pending", {}]
        : command === "GET-ORDER"
          ? ["workgraph_order_get", { order_id: orderId }]
          : [
              "workgraph_order_accept",
              { order_id: orderId, expected_version: Number(version), input_key: key },
            ];
    if (!request.tools.includes(name)) return null;
    if (this.called.has(key)) return null;
    this.called.add(key);
    return {
      id: `call-${key}`,
      type: "function",
      function: { name, arguments: JSON.stringify(args) },
    };
  }

  /** The tool call that answers a request, when its last comms command is a new one. */
  private peerCall(request: TurnRequest): Record<string, unknown> | null {
    const told = [...request.text.matchAll(PEER_CALL)];
    if (told.length === 0) return null;
    const [, command, peerId, body, key] = told[told.length - 1];
    const [name, args]: [string, Record<string, unknown>] =
      command === "LIST-PEERS"
        ? ["peers", {}]
        : ["send_message", { peer_id: peerId, body, handling_mode: "queue" }];
    if (!request.tools.includes(name)) return null;
    if (this.called.has(key)) return null;
    this.called.add(key);
    return {
      id: `call-${key}`,
      type: "function",
      function: { name, arguments: JSON.stringify(args) },
    };
  }

  static async start(): Promise<StandInModel> {
    const server = createHttpServer();
    const model = new StandInModel(server);
    server.on("request", (request, response) => {
      const parts: Buffer[] = [];
      request.on("data", (part: Buffer) => parts.push(part));
      request.on("end", () => {
        const body = JSON.parse(Buffer.concat(parts).toString("utf-8") || "{}") as {
          messages?: unknown;
          tools?: Array<{ function?: { name?: string } }>;
          stream?: boolean;
        };
        const asked: TurnRequest = {
          text: JSON.stringify(body.messages ?? []),
          tools: (body.tools ?? []).map((tool) => tool.function?.name ?? ""),
        };
        model.requests.push(asked);
        const call = model.orderCall(asked) ?? model.peerCall(asked);
        const message =
          call === null
            ? { role: "assistant", content: "observed" }
            : { role: "assistant", content: null, tool_calls: [call] };
        const finished = call === null ? "stop" : "tool_calls";
        const usage = { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 };
        if (body.stream) {
          const base = {
            id: "fake",
            object: "chat.completion.chunk",
            created: 1,
            model: PLACED_MODEL,
          };
          const delta =
            call === null ? message : { role: "assistant", tool_calls: [{ index: 0, ...call }] };
          response.writeHead(200, { "Content-Type": "text/event-stream" });
          for (const chunk of [
            { ...base, choices: [{ index: 0, delta, finish_reason: null }] },
            { ...base, choices: [{ index: 0, delta: {}, finish_reason: finished }] },
            { ...base, choices: [], usage },
          ]) {
            response.write(`data: ${JSON.stringify(chunk)}\n\n`);
          }
          response.end("data: [DONE]\n\n");
          return;
        }
        response.writeHead(200, { "Content-Type": "application/json" });
        response.end(
          JSON.stringify({
            id: "fake",
            object: "chat.completion",
            created: 1,
            model: PLACED_MODEL,
            choices: [{ index: 0, message, finish_reason: finished }],
            usage,
          }),
        );
      });
    });
    await new Promise<void>((resolve, reject) => {
      server.once("error", reject);
      server.listen(0, "127.0.0.1", () => {
        server.off("error", reject);
        resolve();
      });
    });
    return model;
  }

  get baseUrl(): string {
    return `http://127.0.0.1:${(this.server.address() as AddressInfo).port}`;
  }

  /** Wait for the model request of the turn whose message holds `token`. */
  async theTurnThatReports(token: string): Promise<TurnRequest> {
    const deadline = Date.now() + 90_000;
    for (;;) {
      const asked = this.requests.filter((request) => request.text.includes(token));
      if (asked.length > 0) {
        return asked[asked.length - 1];
      }
      assert.ok(Date.now() < deadline, `no turn asked the model with ${token}`);
      await new Promise((resolve) => setTimeout(resolve, 200));
    }
  }

  /**
   * Wait for the model request that carries the result of the tool call
   * `callId`, and resolve that result as the model was given it.
   */
  async theResultOf(callId: string): Promise<string> {
    const deadline = Date.now() + 90_000;
    for (;;) {
      for (const request of this.requests) {
        const messages = JSON.parse(request.text) as Array<Record<string, unknown>>;
        const result = messages.find(
          (message) => message.role === "tool" && message.tool_call_id === callId,
        );
        if (result !== undefined) {
          return typeof result.content === "string"
            ? result.content
            : JSON.stringify(result.content);
        }
      }
      assert.ok(Date.now() < deadline, `no request carried the result of ${callId}`);
      await new Promise((resolve) => setTimeout(resolve, 200));
    }
  }

  /**
   * Whether, within `withinMs`, an agent was handed `token` as a peer
   * message: a request that holds it and is not its sender's own, which
   * holds the command with it.
   */
  async delivered(token: string, withinMs: number): Promise<boolean> {
    const deadline = Date.now() + withinMs;
    for (;;) {
      if (
        this.requests.some(
          (request) => request.text.includes(token) && !request.text.includes(`body=${token}`),
        )
      ) {
        return true;
      }
      if (Date.now() >= deadline) return false;
      await new Promise((resolve) => setTimeout(resolve, 200));
    }
  }

  async close(): Promise<void> {
    await new Promise<void>((resolve) => {
      this.server.close(() => resolve());
      this.server.closeAllConnections();
    });
  }
}

/**
 * The agents the host's configuration declares: one local agent, and one
 * placed on a member host from the moment the row knows that host's id.
 * `placedProfile` is the placed agent's profile; with `localOperator` a
 * second local agent runs on the `operator` profile.
 */
class PlacedRoster {
  placement: string | null = null;

  constructor(
    private readonly placedProfile = "researcher",
    private readonly localOperator = false,
  ) {}

  async roster() {
    const agent = (identity: string, profile = "researcher") => ({
      identity,
      profile,
      addressability: "addressable",
      displayName: null,
      labels: {},
      context: null,
      additionalInstructions: [],
      runtimeModeOverride: "turn_driven",
    });
    const local = this.localOperator
      ? [agent(LOCAL), agent(LOCAL_OPERATOR, "operator")]
      : [agent(LOCAL)];
    return this.placement === null
      ? local
      : [...local, { ...agent(PLACED, this.placedProfile), placement: this.placement }];
  }
}

/** What a placed row launches its gateway with, beside the roster. */
interface PlacedLaunch {
  /** The profile has a skill of its own. */
  skill: boolean;
  /** The host's agent customizer, when the row has one. */
  customizer?: AgentCustomizer;
  /** Agent memory is on, for a profile whose memory switch is on. */
  memory?: boolean;
  /** The mob has the `operator` profile, which gives its agents the mob tools. */
  operator?: boolean;
  /**
   * The launch of the work order rows: the mob is the one of
   * {@link orderMobToml}, whose `keeper` profile gives its placed agents the
   * order tools when this is `"given"`, and the gateway keeps its WorkGraph
   * unless `workgraph` is false.
   */
  workOrders?: "given" | "not_given";
  /** With `workOrders`: false switches the gateway's WorkGraph off. */
  workgraph?: boolean;
  /** The host's topology provider, when the row has one. */
  topology?: TopologyProvider;
}

/**
 * Run `run` over a gateway on a state directory under `dir` whose agents run
 * on the stand-in model at `baseUrl`, launched as `launch` says.
 */
async function withGatewayAndModel(
  dir: string,
  baseUrl: string,
  roster: PlacedRoster,
  launch: PlacedLaunch,
  run: (runtime: MetaRuntime) => Promise<void>,
): Promise<void> {
  mkdirSync(dir, { recursive: true });
  const mobToml = join(dir, "mob.toml");
  writeFileSync(
    mobToml,
    launch.workOrders === undefined
      ? placedMobToml(launch.skill, launch.memory === true, launch.operator === true)
      : orderMobToml(launch.workOrders === "given"),
  );
  const config = join(dir, "config.toml");
  writeFileSync(config, standInConfigToml(baseUrl));
  let builder = Meta.builder()
    .gateway(gatewayBin as string)
    .mob(mobToml)
    .meerkatConfig(config)
    .persistentState(join(dir, "state"))
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    .rosterProvider(roster as any);
  if (launch.customizer !== undefined) {
    builder = builder.agentCustomizer(launch.customizer);
  }
  if (launch.memory === true) {
    builder = builder.agentMemory(true);
  }
  if (launch.workOrders !== undefined) {
    builder = builder.workgraph(launch.workgraph !== false);
  }
  if (launch.topology !== undefined) {
    builder = builder.topologyProvider(launch.topology);
  }
  const runtime = await builder.build();
  try {
    await runtime.waitIdentityBootstrap({ timeoutMs: 120_000 });
    await run(runtime);
  } finally {
    await runtime.shutdown();
  }
}

const PLACED_TOKEN = "outpost-report-5d1c";
const LOCAL_TOKEN = "clerk-report-51c2";

/**
 * Bind a member host, declare an agent placed on it, and send that agent a
 * message: the agent is built on the host, the host holds it, and its turn
 * asks the model. A row with a `check` also sends the local agent a message,
 * and the check is given the bound host's id and the model request of each
 * agent's turn.
 */
async function aPlacedAgentIsBuiltOnItsHostAndTakesAMessage(
  launch: PlacedLaunch,
  check?: (hostId: string, placedTurn: TurnRequest, localTurn: TurnRequest) => void,
): Promise<void> {
  await inScratch(async (dir) => {
    const model = await StandInModel.start();
    const host = new MemberHost(join(dir, "member-host"));
    try {
      host.setConfig(standInConfigToml(model.baseUrl));
      host.start();
      const descriptor = await host.descriptor();
      const roster = new PlacedRoster();
      await withGatewayAndModel(dir, model.baseUrl, roster, launch, async (runtime) => {
        const mob = runtime.mobHandle();
        const bound = await mob.bindHost(descriptor);

        // The host's configuration now declares an agent on that host.
        roster.placement = bound.hostId;
        const reconciled = (await runtime.reconcileIdentity()) as {
          outcomes: Record<string, { error?: unknown }>;
        };
        const placed = reconciled.outcomes[PLACED];
        assert.ok(placed, JSON.stringify(reconciled));
        assert.equal(placed.error ?? null, null, JSON.stringify(placed));

        // The member host holds the agent, and the mob lists it beside the
        // local one.
        const listed = await mob.hosts();
        assert.equal(listed.length, 1);
        assert.equal(listed[0].materializedMemberCount, 1, JSON.stringify(listed[0]));
        assert.deepEqual(
          (await mob.listMembers()).map((member) => member.agentIdentity).sort(),
          [LOCAL, PLACED],
        );

        // A message to the placed agent runs its turn on the member host:
        // the model is asked with the message.
        await runtime.send(PLACED, `Report ${PLACED_TOKEN} in one word.`);
        const placedTurn = await model.theTurnThatReports(PLACED_TOKEN);
        if (check !== undefined) {
          await runtime.send(LOCAL, `Report ${LOCAL_TOKEN} in one word.`);
          check(bound.hostId, placedTurn, await model.theTurnThatReports(LOCAL_TOKEN));
        }
      });
    } finally {
      try {
        await host.stop();
      } finally {
        await model.close();
      }
    }
  });
}

describe("an agent placed on a bound member host", () => {
  it(
    "an agent placed on a bound host is built there and takes a message",
    { skip: skipMemberHost },
    async () => {
      await aPlacedAgentIsBuiltOnItsHostAndTakesAMessage({ skill: true });
    },
  );

  it(
    "an agent without a skill is placed with the gateway's base prompt",
    { skip: skipMemberHost },
    async () => {
      await aPlacedAgentIsBuiltOnItsHostAndTakesAMessage({ skill: false });
    },
  );

  // A host that composes an agent customizer places an agent too. The
  // customizer is asked for the placed agent and is told its placement; the
  // tools it registers are dispatchers of the host's own process, so the
  // local agent's turn is offered the tool and the placed agent, built on its
  // host, is offered its other tools without it.
  //
  // The row pins what this release does, not what a placed agent is meant to
  // have: a placed agent does not get the tools a build callback registers
  // yet. When it does, this row changes with it.
  it(
    "an agent placed under a host customizer is built without the customizer's tools",
    { skip: skipMemberHost },
    async () => {
      const hostTool = "outpost_ledger";
      const asked: Array<[string, string | null]> = [];
      const customizer: AgentCustomizer = {
        customizeBuild: async (_context, spec, draft) => {
          asked.push([spec.identity, spec.placement ?? null]);
          draft.registerTool(hostTool, async (args) => ({ ledger: "ok", echo: args }), {
            description: "Read the outpost's ledger.",
            inputSchema: { type: "object", properties: {} },
          });
        },
      };
      await aPlacedAgentIsBuiltOnItsHostAndTakesAMessage(
        { skill: true, customizer },
        (hostId, placedTurn, localTurn) => {
          assert.ok(
            asked.some(([identity, placement]) => identity === PLACED && placement === hostId),
            JSON.stringify(asked),
          );
          assert.ok(
            asked.some(([identity, placement]) => identity === LOCAL && placement === null),
            JSON.stringify(asked),
          );
          assert.ok(localTurn.tools.includes(hostTool), JSON.stringify(localTurn.tools));
          assert.ok(placedTurn.tools.length > 0, "the placed agent's turn offered no tool at all");
          assert.ok(!placedTurn.tools.includes(hostTool), JSON.stringify(placedTurn.tools));
        },
      );
    },
  );

  // Agent memory is kept by the gateway's process: an agent's `memory` tool
  // is a dispatcher of that process, and the protocol text of its build tells
  // it to use that tool. The local agent's turn is given both. The agent
  // placed on a member host is built there without the tool and without a
  // word about it.
  //
  // The row pins what this release does, not what a placed agent is meant to
  // have: a placed agent does not get agent memory yet. When it does, this
  // row changes with it.
  it(
    "an agent placed under agent memory is built without the memory surface",
    { skip: skipMemberHost },
    async () => {
      const memoryTool = "memory";
      const recorderProtocol = "Memory recorder protocol";
      await aPlacedAgentIsBuiltOnItsHostAndTakesAMessage(
        { skill: true, memory: true },
        (_hostId, placedTurn, localTurn) => {
          assert.ok(localTurn.tools.includes(memoryTool), JSON.stringify(localTurn.tools));
          assert.ok(localTurn.text.includes(recorderProtocol), localTurn.text.slice(0, 2000));
          assert.ok(placedTurn.tools.length > 0, "the placed agent's turn offered no tool at all");
          assert.ok(!placedTurn.tools.includes(memoryTool), JSON.stringify(placedTurn.tools));
          assert.ok(!placedTurn.text.includes(recorderProtocol), placedTurn.text.slice(0, 2000));
        },
      );
    },
  );

  // This release does not place an agent whose profile gives the mob tools
  // (`tools.mob`): built on a member host, such an agent would hold the mob's
  // operator tools with nothing of the gateway bounding them. The reconcile
  // answers that agent refused, with the refusal's kind and the profile in
  // its text, and nothing reaches the member host. An agent of the same
  // profile that stays on the gateway's host is built as before.
  //
  // The row pins a limit of this release: an agent placed on a member host is
  // meant to differ from a local one as little as it can.
  it(
    "an agent whose profile gives the mob tools is not placed yet",
    { skip: skipMemberHost },
    async () => {
      const refusalKind = "placed_member_mob_tools_unsupported";
      await inScratch(async (dir) => {
        const model = await StandInModel.start();
        const host = new MemberHost(join(dir, "member-host"));
        try {
          host.setConfig(standInConfigToml(model.baseUrl));
          host.start();
          const descriptor = await host.descriptor();
          const roster = new PlacedRoster("operator", true);
          await withGatewayAndModel(
            dir,
            model.baseUrl,
            roster,
            { skill: true, operator: true },
            async (runtime) => {
              const mob = runtime.mobHandle();
              const bound = await mob.bindHost(descriptor);

              // The host's configuration now declares an agent of the
              // operator profile on that host.
              roster.placement = bound.hostId;
              const reconciled = (await runtime.reconcileIdentity()) as {
                outcomes: Record<string, { outcome?: string; error?: { message?: string } | null }>;
              };
              const refused = reconciled.outcomes[PLACED];
              assert.ok(refused, JSON.stringify(reconciled));
              assert.equal(refused.outcome, "refused", JSON.stringify(refused));
              const message = refused.error?.message ?? "";
              assert.ok(message.includes(refusalKind), JSON.stringify(refused));
              assert.ok(message.includes("'operator'"), JSON.stringify(refused));

              // Nothing was built on the member host.
              const listed = await mob.hosts();
              assert.equal(listed.length, 1);
              assert.equal(listed[0].materializedMemberCount, 0, JSON.stringify(listed[0]));

              // The same profile on the gateway's own host is built as
              // before, and the local agents are the mob's members.
              const local = reconciled.outcomes[LOCAL_OPERATOR];
              assert.ok(local, JSON.stringify(reconciled));
              assert.equal(local.error ?? null, null, JSON.stringify(local));
              const members = (await mob.listMembers()).map((member) => member.agentIdentity);
              assert.ok(members.includes(LOCAL), JSON.stringify(members));
              assert.ok(members.includes(LOCAL_OPERATOR), JSON.stringify(members));
            },
          );
        } finally {
          try {
            await host.stop();
          } finally {
            await model.close();
          }
        }
      });
    },
  );
});

// ---------------------------------------------------------------------------
// A work order for an agent placed on a member host
// ---------------------------------------------------------------------------
//
// The WorkGraph stays with the gateway, so an agent built on a member host
// has none of its own. Four order tools reach it there when both sides chose
// that: the mob definition gives the agent's profile the tools for its placed
// agents, and the member host was started with `--member-work-orders`. A call
// of such a tool travels to the gateway's host, which runs it as that agent.

/** What a work order row is handed once its agent is declared on the bound host. */
interface KeeperOnAHost {
  runtime: MetaRuntime;
  model: StandInModel;
  /** Whether the bound host declared that it serves member work orders. */
  hostServesOrders: boolean;
  /** The reconcile's outcome for the placed agent. */
  placed: { outcome?: unknown; error?: unknown };
}

/**
 * Bind a member host to a gateway, and declare an agent of the `keeper`
 * profile on it. `given` says whether the profile gives its placed agents the
 * order tools, `hostServes` whether the member host was started with
 * `--member-work-orders`, `workgraph` (true unless stated) whether the gateway
 * keeps its WorkGraph.
 */
async function withAKeeperDeclaredOnAHost(
  choice: { given: boolean; hostServes: boolean; workgraph?: boolean },
  run: (row: KeeperOnAHost) => Promise<void>,
): Promise<void> {
  await inScratch(async (dir) => {
    const model = await StandInModel.start();
    const host = new MemberHost(join(dir, "member-host"), undefined, choice.hostServes);
    try {
      host.setConfig(standInConfigToml(model.baseUrl));
      host.start();
      const descriptor = await host.descriptor();
      const roster = new PlacedRoster(KEEPER);
      const launch: PlacedLaunch = {
        skill: true,
        workOrders: choice.given ? "given" : "not_given",
        workgraph: choice.workgraph,
      };
      await withGatewayAndModel(dir, model.baseUrl, roster, launch, async (runtime) => {
        const bound = await runtime.mobHandle().bindHost(descriptor);
        roster.placement = bound.hostId;
        const reconciled = (await runtime.reconcileIdentity()) as {
          outcomes: Record<string, { outcome?: unknown; error?: unknown }>;
        };
        const placed = reconciled.outcomes[PLACED];
        assert.ok(placed, JSON.stringify(reconciled));
        await run({
          runtime,
          model,
          hostServesOrders: bound.capabilities.memberWorkOrders === true,
          placed,
        });
      });
    } finally {
      try {
        await host.stop();
      } finally {
        await model.close();
      }
    }
  });
}

/** The WorkGraph tools the model request of a turn offers, sorted. */
function workGraphToolsOf(turn: TurnRequest): string[] {
  return turn.tools.filter((tool) => tool.startsWith("workgraph_")).sort();
}

describe("a work order for an agent placed on a bound member host", () => {
  it(
    "a placed agent accepts a work order through its own turn",
    { skip: skipMemberHost },
    async () => {
      await withAKeeperDeclaredOnAHost(
        { given: true, hostServes: true },
        async ({ runtime, model, hostServesOrders, placed }) => {
          assert.equal(hostServesOrders, true);
          assert.equal(placed.error ?? null, null, JSON.stringify(placed));
          const mob = runtime.mobHandle();

          // The placed agent's turn is offered the four order tools, and no
          // other tool of the WorkGraph.
          await runtime.send(PLACED, `Report ${PLACED_TOKEN} in one word.`);
          const turn = await model.theTurnThatReports(PLACED_TOKEN);
          assert.deepEqual(workGraphToolsOf(turn), [...ORDER_TOOLS], JSON.stringify(turn.tools));

          // The host declares the placed agent an acceptor, which pins its
          // seat, and offers it work.
          const declared = await mob.workgraphExchangesApply(ORDER_EXCHANGE);
          const seat = declared.members.find(
            (member) => member.mob === MOB_ID && member.member === PLACED,
          );
          assert.equal(seat?.pinned, true, JSON.stringify(declared.members));
          const offered = await mob.workgraphOrdersOffer(
            "host-offers-1",
            workOrderAssign(PLACED, "Review the outpost's ledger"),
          );
          assert.equal(offered.outcome, "committed", JSON.stringify(offered));
          const orderId = offered.orderId;
          assert.ok(orderId, JSON.stringify(offered));
          const before = await mob.workgraphOrdersGet(orderId);
          assert.equal(before.state, "offered", JSON.stringify(before));
          assert.notEqual(before.version, null, JSON.stringify(before));

          // The placed agent reads its orders with its own tools, on the
          // member host: its pending list holds the offer and nothing else,
          // and a get reads the order whole, with the agent as its acceptor.
          await runtime.send(PLACED, "PENDING-ORDERS key=outpost-lists-1");
          const pending = JSON.parse(await model.theResultOf("call-outpost-lists-1")) as {
            rows: Array<{ id?: unknown; state?: unknown }>;
          };
          assert.deepEqual(
            pending.rows.map((row) => [row.id, row.state]),
            [[orderId, "offered"]],
            JSON.stringify(pending),
          );
          await runtime.send(PLACED, `GET-ORDER id=${orderId} key=outpost-reads-1`);
          const read = (
            JSON.parse(await model.theResultOf("call-outpost-reads-1")) as {
              order: {
                id?: unknown;
                state?: unknown;
                version?: unknown;
                acceptor?: { key?: { id?: unknown } };
              };
            }
          ).order;
          assert.deepEqual(
            [read.id, read.state, read.version],
            [orderId, "offered", before.version],
            JSON.stringify(read),
          );
          assert.match(String(read.acceptor?.key?.id), new RegExp(`/agent/${PLACED}$`));

          // Told to, the placed agent's own turn accepts the order at the
          // version it read: its model calls `workgraph_order_accept` on the
          // member host, and the call's answer says the accept committed.
          const key = "outpost-accepts-1";
          await runtime.send(
            PLACED,
            `ACCEPT-ORDER id=${orderId} version=${String(read.version)} key=${key}`,
          );
          const answered = await model.theResultOf(`call-${key}`);
          const answer = JSON.parse(answered) as Record<string, unknown>;
          assert.equal(answer.outcome, "committed", answered);

          // The host reads the order accepted, and the accept is the agent's
          // own: the order's last decision names the mob's member, not the
          // host.
          const after = await mob.workgraphOrdersGet(orderId);
          assert.equal(after.state, "accepted", JSON.stringify(after));
          const decision = after.decisions[after.decisions.length - 1] as
            | { input?: unknown; actor?: { source?: unknown } }
            | undefined;
          assert.equal(decision?.input, "accept", JSON.stringify(after.decisions));
          assert.equal(decision?.actor?.source, "mob_member", JSON.stringify(after.decisions));
        },
      );
    },
  );

  it(
    "a placed agent whose profile does not give the order tools is offered none",
    { skip: skipMemberHost },
    async () => {
      await withAKeeperDeclaredOnAHost(
        { given: false, hostServes: true },
        async ({ runtime, model, hostServesOrders, placed }) => {
          assert.equal(hostServesOrders, true);
          assert.equal(placed.error ?? null, null, JSON.stringify(placed));
          await runtime.send(PLACED, `Report ${PLACED_TOKEN} in one word.`);
          const turn = await model.theTurnThatReports(PLACED_TOKEN);
          assert.ok(turn.tools.length > 0, "the placed agent's turn offered no tool at all");
          assert.deepEqual(workGraphToolsOf(turn), [], JSON.stringify(turn.tools));

          // The host cannot hand such an agent work either. The exchange
          // declaration that names it an acceptor reads its seat not pinned,
          // and an offer to it is refused with nothing written.
          const mob = runtime.mobHandle();
          const declared = await mob.workgraphExchangesApply(ORDER_EXCHANGE);
          const seat = declared.members.find(
            (member) => member.mob === MOB_ID && member.member === PLACED,
          );
          assert.equal(seat?.standing, "not_pinned", JSON.stringify(declared.members));
          assert.equal(seat?.reason, "no_live_seat", JSON.stringify(declared.members));
          await assert.rejects(
            mob.workgraphOrdersOffer(
              "host-offers-1",
              workOrderAssign(PLACED, "Review the outpost's ledger"),
            ),
            (error: unknown) => {
              assert.ok(error instanceof WorkOrderRefusedError, String(error));
              assert.equal(error.code, WORK_ORDER_REFUSED_CODE);
              assert.equal(error.kind, "authority_not_live", JSON.stringify(error.details));
              return true;
            },
          );
        },
      );
    },
  );

  it(
    "a member host started without its work order option is given no such agent",
    { skip: skipMemberHost },
    async () => {
      await withAKeeperDeclaredOnAHost(
        { given: true, hostServes: false },
        async ({ runtime, hostServesOrders, placed }) => {
          assert.equal(hostServesOrders, false);
          // The placement is refused before anything is sent to the host, in
          // the mob's own words, and the host holds no agent.
          assert.equal(placed.outcome, "refused", JSON.stringify(placed));
          assert.equal(
            (placed.error as { code?: unknown } | undefined)?.code,
            -32603,
            JSON.stringify(placed),
          );
          assert.match(
            JSON.stringify(placed.error ?? null),
            /did not declare member work orders/,
            JSON.stringify(placed),
          );
          const hosts = await runtime.mobHandle().hosts();
          assert.equal(hosts.length, 1);
          assert.equal(hosts[0].materializedMemberCount, 0, JSON.stringify(hosts[0]));
        },
      );
    },
  );

  it(
    "a gateway whose WorkGraph is off places no agent with the order tools",
    { skip: skipMemberHost },
    async () => {
      await withAKeeperDeclaredOnAHost(
        { given: true, hostServes: true, workgraph: false },
        async ({ runtime, hostServesOrders, placed }) => {
          assert.equal(hostServesOrders, true);
          // The order tools run on the gateway's WorkGraph. A gateway whose
          // WorkGraph is switched off refuses the placement before anything
          // is sent to the host, in the words a local agent with WorkGraph
          // tools is refused with there, and the host holds no agent.
          assert.equal(placed.outcome, "refused", JSON.stringify(placed));
          assert.equal(
            (placed.error as { code?: unknown } | undefined)?.code,
            -32603,
            JSON.stringify(placed),
          );
          assert.match(
            JSON.stringify(placed.error ?? null),
            /without a host-issued namespace grant/,
            JSON.stringify(placed),
          );
          const hosts = await runtime.mobHandle().hosts();
          assert.equal(hosts.length, 1);
          assert.equal(hosts[0].materializedMemberCount, 0, JSON.stringify(hosts[0]));
        },
      );
    },
  );
});

// ---------------------------------------------------------------------------
// A wire between a placed agent and an agent the gateway itself runs.
// ---------------------------------------------------------------------------

/**
 * A retire that Core does not carry out now and that a later call may: the
 * agent is being built, or has work in flight.
 */
const NOT_NOW = -32052;
/** What a retire that was taken answers. */
const RETIRED = { identity: LOCAL, cleanup_warning: null };
/**
 * How a retire of the gateway's agent of such a wire is refused: as an
 * internal error, whose message ends with the mob's reason. The message is
 * no contract: the rows hold its ending to tell this refusal from any other
 * internal error.
 */
const REFUSED = -32603;
const STAYS_BUILT = "a member wired to a placed member stays live while that wiring exists";
/** The reason a retire of the placed agent itself is refused with. */
const HOST_OWNED = "a placed member's materialization is owned by its member host";

/** The name the placed agent has as a peer of the local one. */
const PLACED_PEER = `${MOB_ID}/researcher/${PLACED}`;

const FROM_LOCAL = "wire-from-clerk-3d1f";
const FROM_PLACED = "wire-from-outpost-8a27";

/**
 * The host's topology: the one wire between the local agent and the placed
 * one, while the row has it on.
 */
class TheWire implements TopologyProvider {
  on = false;

  async computeEdges() {
    return this.on ? [{ a: LOCAL, b: PLACED }] : [];
  }
}

/**
 * The gateway and its mob, the stand-in model, the roster the host declares,
 * and the wire the host's topology names.
 */
interface WireScene {
  runtime: MetaRuntime;
  model: StandInModel;
  roster: PlacedRoster;
  /** The host's topology: the wire, while a row has it on. */
  wire: TheWire;
  /** The row's scratch directory: the gateway logs into `gateway.log` under it. */
  dir: string;
  /** The id the mob knows the bound member host by. */
  hostId: string;
  /** Whom the mob lists each agent as wired to. */
  wired(): Promise<Record<string, string[]>>;
  /**
   * The host's topology names the wire and the gateway applies it: the
   * wiring call answers and names the wire as made, and the mob lists it on
   * both agents.
   */
  makeTheWire(): Promise<void>;
  /** The gateway applies the host's topology, and resolves its report. */
  reconcileEdges(): Promise<ReconcileEdgesReport>;
  /** A message to the local agent runs its turn: the model is asked with it. */
  aTurnOfTheLocalAgent(token: string): Promise<void>;
  /** Have `agent` call its `peers` tool, and resolve the peers the tool listed. */
  thePeersOf(agent: string, key: string): Promise<Array<{ name: string; peer_id: string }>>;
}

/** The scene over one start of the gateway. */
function wireSceneOver(
  runtime: MetaRuntime,
  model: StandInModel,
  roster: PlacedRoster,
  wire: TheWire,
  dir: string,
  hostId: string,
): WireScene {
  const mob = runtime.mobHandle();
  const wired = async (): Promise<Record<string, string[]>> =>
    Object.fromEntries(
      (await mob.listMembers()).map((member) => [
        member.agentIdentity,
        [...member.wiredTo].sort(),
      ]),
    );
  return {
    runtime,
    model,
    roster,
    wire,
    dir,
    hostId,
    wired,
    async makeTheWire() {
      wire.on = true;
      const report = await mob.reconcileEdges();
      assert.equal(report.isComplete, true, JSON.stringify(report));
      assert.deepEqual(report.wiredEdges, [{ a: LOCAL, b: PLACED }]);
      assert.deepEqual(await wired(), { [LOCAL]: [PLACED], [PLACED]: [LOCAL] });
    },
    reconcileEdges: () => mob.reconcileEdges(),
    async aTurnOfTheLocalAgent(token) {
      await runtime.send(LOCAL, `Report ${token} in one word.`);
      await model.theTurnThatReports(token);
    },
    async thePeersOf(agent, key) {
      await runtime.send(agent, `LIST-PEERS key=${key}`);
      const answer = JSON.parse(await model.theResultOf(`call-${key}`)) as {
        peers: Array<{ name: string; peer_id: string }>;
      };
      return answer.peers;
    },
  };
}

/**
 * Run `run` over a gateway and a bound member host with one local agent and
 * one placed agent, not wired yet. The placed agent is built by a message of
 * its own. With `startedAgain`, the gateway is then started again on its
 * state, and `startedAgain` runs over that start.
 */
async function withAGatewayAndAPlacedAgent(
  run: (scene: WireScene) => Promise<void>,
  startedAgain?: (scene: WireScene) => Promise<void>,
): Promise<void> {
  await inScratch(async (dir) => {
    const model = await StandInModel.start();
    const host = new MemberHost(join(dir, "member-host"));
    try {
      host.setConfig(standInConfigToml(model.baseUrl));
      host.start();
      const descriptor = await host.descriptor();
      const roster = new PlacedRoster();
      const wire = new TheWire();
      const launch: PlacedLaunch = { skill: true, topology: wire };
      let hostId = "";
      await withGatewayAndModel(dir, model.baseUrl, roster, launch, async (runtime) => {
        const bound = await runtime.mobHandle().bindHost(descriptor);
        hostId = bound.hostId;
        roster.placement = bound.hostId;
        const reconciled = (await runtime.reconcileIdentity()) as {
          outcomes: Record<string, { error?: unknown }>;
        };
        const placed = reconciled.outcomes[PLACED];
        assert.ok(placed, JSON.stringify(reconciled));
        assert.equal(placed.error ?? null, null, JSON.stringify(placed));
        await runtime.send(PLACED, `Report ${PLACED_TOKEN} in one word.`);
        await model.theTurnThatReports(PLACED_TOKEN);
        await run(wireSceneOver(runtime, model, roster, wire, dir, hostId));
      });
      if (startedAgain !== undefined) {
        await withGatewayAndModel(dir, model.baseUrl, roster, launch, async (runtime) => {
          await startedAgain(wireSceneOver(runtime, model, roster, wire, dir, hostId));
        });
      }
    } finally {
      try {
        await host.stop();
      } finally {
        await model.close();
      }
    }
  });
}

/**
 * Retire `identity` and resolve what the gateway answered: the result, or
 * the refusal. A retire that Core does not carry out now is asked again for
 * up to `withinMs`.
 */
async function theRetireOf(
  runtime: MetaRuntime,
  identity: string,
  withinMs = 60_000,
): Promise<unknown> {
  const deadline = Date.now() + withinMs;
  for (;;) {
    try {
      return await runtime.retire(identity);
    } catch (error) {
      assert.ok(error instanceof RpcError, String(error));
      if (error.code !== NOT_NOW || Date.now() >= deadline) return error;
    }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
}

/**
 * The wiring call's report of a wire the topology names no longer and the
 * gateway could not take away: one failed operation, the unwire of that
 * edge, and a report that is not complete. The wire is listed neither as
 * taken away nor as waiting for a member.
 */
function theFailedUnwireOfTheWire(report: ReconcileEdgesReport): void {
  assert.equal(report.isComplete, false, JSON.stringify(report));
  assert.deepEqual(
    report.failures.map((failure) => [failure.edge, failure.operation]),
    [[{ a: LOCAL, b: PLACED }, "unwire"]],
    JSON.stringify(report),
  );
  assert.ok(report.failures[0].error, JSON.stringify(report));
  assert.deepEqual(report.unwiredEdges, []);
  assert.deepEqual(report.skippedMissingMembers, []);
}

describe("a wire between a placed agent and an agent of the gateway", () => {
  it(
    "the gateway's agent of such a wire is not retired while the wire stands",
    { skip: skipMemberHost },
    async () => {
      await withAGatewayAndAPlacedAgent(async (scene) => {
        // With no wire the retire is taken, and the agent's next message
        // runs its turn.
        await scene.aTurnOfTheLocalAgent(LOCAL_TOKEN);
        assert.deepEqual(await theRetireOf(scene.runtime, LOCAL), RETIRED);
        await scene.aTurnOfTheLocalAgent("clerk-before-the-wire-7b4d");

        // With the wire the retire is refused, and says why.
        await scene.makeTheWire();
        const refusal = await theRetireOf(scene.runtime, LOCAL);
        assert.ok(refusal instanceof RpcError, JSON.stringify(refusal));
        assert.equal(refusal.code, REFUSED);
        assert.ok(refusal.message.endsWith(STAYS_BUILT), refusal.message);
        // A second call is answered the same: nothing was half done.
        const again = await theRetireOf(scene.runtime, LOCAL);
        assert.ok(again instanceof RpcError, JSON.stringify(again));
        assert.deepEqual([again.code, again.message], [refusal.code, refusal.message]);

        // The agent is as it was: the mob lists it with its wire, and a
        // message to it runs its turn.
        assert.deepEqual(await scene.wired(), { [LOCAL]: [PLACED], [PLACED]: [LOCAL] });
        await scene.aTurnOfTheLocalAgent("clerk-after-the-refusal-2c9e");

        // The placed agent's own retire is refused the same way: its member
        // host owns its build.
        const placed = await theRetireOf(scene.runtime, PLACED);
        assert.ok(placed instanceof RpcError, JSON.stringify(placed));
        assert.equal(placed.code, REFUSED);
        assert.ok(placed.message.endsWith(HOST_OWNED), placed.message);
      });
    },
  );

  it(
    "the gateway's agent at rest is built when it is wired to a placed agent",
    { skip: skipMemberHost },
    async () => {
      await withAGatewayAndAPlacedAgent(async (scene) => {
        // The local agent is put to rest: with no wire its retire is taken.
        await scene.aTurnOfTheLocalAgent(LOCAL_TOKEN);
        assert.deepEqual(await theRetireOf(scene.runtime, LOCAL), RETIRED);

        // The wire is made, and nothing is sent to the local agent. A retire
        // of an agent at rest is taken, since there is nothing to release;
        // this one is refused as the retire of a built agent with such a
        // wire is: the wiring built the agent.
        await scene.makeTheWire();
        const refusal = await theRetireOf(scene.runtime, LOCAL, 90_000);
        assert.ok(refusal instanceof RpcError, JSON.stringify(refusal));
        assert.equal(refusal.code, REFUSED);
        assert.ok(refusal.message.endsWith(STAYS_BUILT), refusal.message);
      });
    },
  );

  it(
    "the wire goes when the roster names the placed agent no longer",
    { skip: skipMemberHost },
    async () => {
      await withAGatewayAndAPlacedAgent(async (scene) => {
        await scene.aTurnOfTheLocalAgent(LOCAL_TOKEN);
        await scene.makeTheWire();
        const refusal = await theRetireOf(scene.runtime, LOCAL);
        assert.ok(refusal instanceof RpcError, JSON.stringify(refusal));

        // The roster names the placed agent no longer, and is reconciled:
        // the placed agent is retired and the wire goes with it. The
        // topology still names the wire.
        scene.roster.placement = null;
        const reconciled = (await scene.runtime.reconcileIdentity()) as {
          outcomes: Record<string, { error?: unknown }>;
        };
        assert.deepEqual(Object.keys(reconciled.outcomes), [LOCAL]);
        assert.equal(reconciled.outcomes[LOCAL].error ?? null, null, JSON.stringify(reconciled));
        assert.deepEqual(await scene.wired(), { [LOCAL]: [] });

        // A retire of the gateway's agent is taken again, and its next
        // message runs its turn.
        assert.deepEqual(await theRetireOf(scene.runtime, LOCAL), RETIRED);
        await scene.aTurnOfTheLocalAgent("clerk-after-the-wire-9f02");
      });
    },
  );

  it(
    "a wire the topology names no longer is not taken away, and the wiring call says so",
    { skip: skipMemberHost },
    async () => {
      await withAGatewayAndAPlacedAgent(async (scene) => {
        await scene.aTurnOfTheLocalAgent(LOCAL_TOKEN);
        await scene.makeTheWire();

        // The host's topology names the wire no longer. A gateway that names
        // no address for its own agents does not take such a wire away, and
        // the wiring call says so.
        scene.wire.on = false;
        theFailedUnwireOfTheWire(await scene.reconcileEdges());
        assert.deepEqual(await scene.wired(), { [LOCAL]: [PLACED], [PLACED]: [LOCAL] });
        // A second call reports the same: the wire is asked for again.
        theFailedUnwireOfTheWire(await scene.reconcileEdges());
      });
    },
  );

  it(
    "a gateway starts again while its topology does not name the wire",
    { skip: skipMemberHost },
    async () => {
      await withAGatewayAndAPlacedAgent(
        async (scene) => {
          await scene.aTurnOfTheLocalAgent(LOCAL_TOKEN);
          await scene.makeTheWire();
          // The topology stops naming the wire, and nothing is asked of the
          // gateway before it goes down: the start is the first to meet the
          // wire it cannot take away.
          scene.wire.on = false;
        },
        async (scene) => {
          // The gateway is up, and the wire stands. The start itself said
          // which operation failed, in the gateway's log (no wiring call
          // was made since the topology changed); the wiring call reports
          // it, and the local agent takes a message.
          assert.deepEqual(await scene.wired(), { [LOCAL]: [PLACED], [PLACED]: [LOCAL] });
          const log = readFileSync(join(scene.dir, "gateway.log"), "utf8");
          assert.match(log, /edge reconcile operation failed/);
          theFailedUnwireOfTheWire(await scene.reconcileEdges());
          await scene.aTurnOfTheLocalAgent("clerk-after-the-start-5e1a");
        },
      );
    },
  );

  it(
    "the wire delivers in neither direction on a gateway with no address for its agents",
    { skip: skipMemberHost },
    async () => {
      await withAGatewayAndAPlacedAgent(async (scene) => {
        const { runtime, model } = scene;
        await scene.aTurnOfTheLocalAgent(LOCAL_TOKEN);
        await scene.makeTheWire();

        // The local agent lists the placed one, at the member host's
        // address. The placed agent lists nobody: its host was never sent
        // the local agent's route.
        const localPeers = await scene.thePeersOf(LOCAL, "local-peers-0");
        assert.deepEqual(
          localPeers.map((peer) => peer.name),
          [PLACED_PEER],
        );
        assert.deepEqual(await scene.thePeersOf(PLACED, "placed-peers-0"), []);

        // Local to placed: the member host takes the connection and does
        // not acknowledge a sender its agent does not trust. The send ends
        // as an outcome that is not known, and nothing reaches the placed
        // agent.
        await runtime.send(
          LOCAL,
          `SEND-PEER peer_id=${localPeers[0].peer_id} body=${FROM_LOCAL} key=send-local-0`,
        );
        assert.match(
          await model.theResultOf("call-send-local-0"),
          /peer delivery outcome is ambiguous/,
        );
        assert.equal(await model.delivered(FROM_LOCAL, 15_000), false);

        // Placed to local: the placed agent holds no route to the local
        // agent, whatever id it is given.
        const localId = (await runtime.mobHandle().peerInfo(LOCAL)).peer_id;
        await runtime.send(
          PLACED,
          `SEND-PEER peer_id=${localId} body=${FROM_PLACED} key=send-placed-0`,
        );
        assert.match(
          await model.theResultOf("call-send-placed-0"),
          /peer_not_found_or_not_trusted/,
        );
        assert.equal(await model.delivered(FROM_PLACED, 15_000), false);

        // The gateway says what is owed, and to which agent's route.
        const log = readFileSync(join(scene.dir, "gateway.log"), "utf8");
        assert.match(log, /route-install drain left obligation pending/);
        assert.ok(log.includes(`local member '${LOCAL}'`));
      });
    },
  );
});
