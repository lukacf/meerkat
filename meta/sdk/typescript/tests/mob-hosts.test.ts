/**
 * `MobHandle` wrappers of a mob's member hosts
 * (`meta/mob_hosts/{list, bind, revoke}`).
 *
 * `hosts`, `bindHost` and `revokeHost` each send their method with exactly
 * the params they name, on the mob the handle is for: the handle of the
 * launch's own mob names no mob, the handle of a named mob names it. The
 * answers are typed, and an answer this SDK cannot read is a contract
 * mismatch, never an empty list or a host without facts. A refusal of the
 * gateway is thrown with the code and data it came with. The bootstrap token
 * of a binding descriptor is sent once, in the bind request, and kept
 * nowhere: no property, no error.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";

import * as sdk from "../src/index.js";
import {
  AnnouncementRefusedError,
  CapabilityUnavailableError,
  ContractMismatchError,
  MOB_HOST_OUTCOME_UNCERTAIN_KIND,
  MobHostOutcomeUncertainError,
  RpcError,
} from "../src/errors.js";
import { MetaRuntime, MobHandle } from "../src/runtime.js";
import { parseMobHostCapabilities, parseMobHostStatus } from "../src/types.js";
import { runtimeConfig } from "./runtime-config.js";

type Reply = { result: unknown } | { error: Record<string, unknown> };
type Sent = { method: string; params: Record<string, unknown> };

const TOKEN = "mob-host-bootstrap-token-9b41c07e";
const HOST_ID = "ed25519:host-a";
const DESCRIPTOR = {
  kind: "host",
  address: "tcp://127.0.0.1:4300",
  identity: {
    kind: "ed25519_public_key",
    public_key: "ed25519:11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=",
  },
  bootstrap_token: TOKEN,
};
const CAPABILITIES = {
  protocol_min: 4,
  protocol_max: 4,
  engine_version: "0.9.22",
  durable_sessions: true,
  autonomous_members: true,
  hard_cancel_member: true,
  tracked_input_cancel: true,
  memory_store: false,
  mcp: true,
  resolvable_providers: ["anthropic", "openai"],
  approval_forwarding: false,
};
const BOUND_HOST = {
  host_id: HOST_ID,
  endpoint: "tcp://127.0.0.1:4300",
  bind_phase: "bound",
  authority_epoch: 3,
  capabilities: CAPABILITIES,
  control_reachability: "reachable",
  last_seen_ms: 120,
  freshness_reason: "host_status",
  materialized_member_count: 2,
};
const REQUESTED_HOST = {
  host_id: "ed25519:host-b",
  bind_phase: "requested",
  materialized_member_count: 0,
};
const BIND_ANSWER = { host_id: HOST_ID, capabilities: CAPABILITIES, authority_epoch: 3 };
const REVOKE_ANSWER = { host_id: HOST_ID, released_members: ["worker-1", "worker-2"] };

const ANSWERS: Readonly<Record<string, Reply>> = {
  "meta/mob_hosts/list": { result: { hosts: [BOUND_HOST, REQUESTED_HOST] } },
  "meta/mob_hosts/bind": { result: BIND_ANSWER },
  "meta/mob_hosts/revoke": { result: REVOKE_ANSWER },
};

interface Scripted {
  readonly handle: MobHandle;
  readonly rt: MetaRuntime;
  /** Every request the transport was given. */
  readonly sent: Sent[];
  /** The transport wait each of those requests was given. */
  readonly waits: Array<number | undefined>;
  /** The transport, as the runtime holds it. */
  readonly transport: Record<string, unknown>;
}

/**
 * A handle over a transport that records every request and answers by
 * method: `answers` gives a method its reply, any other method answers an
 * empty result, and `meta/capabilities` answers the `features` given.
 */
function scripted(
  answers: Readonly<Record<string, Reply>> = {},
  options: { mobId?: string; features?: readonly string[] } = {},
): Scripted {
  const rt = new MetaRuntime(runtimeConfig());
  const sent: Sent[] = [];
  const waits: Array<number | undefined> = [];
  const transport: Record<string, unknown> = {
    sendAsync: async (request: Record<string, unknown>, given?: { timeoutMs?: number }) => {
      await Promise.resolve();
      const wire = JSON.parse(JSON.stringify(request)) as Record<string, unknown>;
      const method = String(wire.method);
      sent.push({ method, params: (wire.params ?? {}) as Record<string, unknown> });
      waits.push(given?.timeoutMs);
      const own = answers[method];
      if (own !== undefined) return { jsonrpc: "2.0", id: request.id, ...own };
      const result =
        method === "meta/capabilities"
          ? {
              contract_version: "0.9.22",
              methods: [],
              loaded_modules: [],
              feature_capabilities: [...(options.features ?? [])],
            }
          : {};
      return { jsonrpc: "2.0", id: request.id, result };
    },
  };
  const internals = rt as unknown as Record<string, unknown>;
  internals._running = true;
  internals._transport = transport;
  const handle = options.mobId === undefined ? rt.mobHandle() : rt.mob(options.mobId);
  return { handle, rt, sent, waits, transport };
}

/** What `work` rejects with. */
async function rejection(work: Promise<unknown>): Promise<unknown> {
  return work.then(
    () => assert.fail("the call rejects"),
    (error: unknown) => error,
  );
}

/** Everything `holder` holds, as text: its own properties, whatever their kind. */
function held(holder: object): string {
  const seen = new Set<unknown>();
  const walk = (value: unknown, depth: number): string => {
    if (typeof value === "string") return value;
    if (typeof value !== "object" || value === null || seen.has(value) || depth > 6) return "";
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

/**
 * Everything written through the console and to the process's error stream
 * while `work` runs, as text. The output stream is left alone: the test
 * runner reports on it.
 */
async function written(work: () => Promise<void>): Promise<string> {
  const lines: string[] = [];
  const text = (part: unknown): string =>
    typeof part === "string"
      ? part
      : part instanceof Uint8Array
        ? Buffer.from(part).toString()
        : held(Object(part));
  const names = ["log", "debug", "info", "warn", "error", "trace"] as const;
  const kept = names.map((name) => console[name]);
  const errorStream = process.stderr;
  const keptWrite = errorStream.write;
  names.forEach((name) => {
    console[name] = (...parts: unknown[]) => {
      lines.push(parts.map(text).join(" "));
    };
  });
  errorStream.write = ((chunk: unknown) => {
    lines.push(text(chunk));
    return true;
  }) as typeof errorStream.write;
  try {
    await work();
  } finally {
    names.forEach((name, index) => {
      console[name] = kept[index];
    });
    errorStream.write = keptWrite;
  }
  return lines.join("\n");
}

describe("MobHandle member host wrappers", () => {
  it("send each method with exactly its params", async () => {
    const { handle, sent } = scripted(ANSWERS);
    await handle.hosts();
    await handle.bindHost(DESCRIPTOR);
    await handle.revokeHost(HOST_ID);
    assert.deepEqual(sent, [
      { method: "meta/mob_hosts/list", params: {} },
      { method: "meta/mob_hosts/bind", params: { descriptor: DESCRIPTOR } },
      { method: "meta/mob_hosts/revoke", params: { host_id: HOST_ID } },
    ]);
  });

  it("name the mob of a named handle on each request", async () => {
    const { handle, sent } = scripted(ANSWERS, { mobId: "mob-b", features: ["mob_addressing"] });
    await handle.hosts();
    await handle.bindHost(DESCRIPTOR);
    await handle.revokeHost(HOST_ID);
    assert.deepEqual(sent, [
      // The one capability read of a named handle: the host's own answer.
      { method: "meta/capabilities", params: {} },
      { method: "meta/mob_hosts/list", params: { mob_id: "mob-b" } },
      { method: "meta/mob_hosts/bind", params: { descriptor: DESCRIPTOR, mob_id: "mob-b" } },
      { method: "meta/mob_hosts/revoke", params: { host_id: HOST_ID, mob_id: "mob-b" } },
    ]);
  });

  it("send nothing from a named handle to a gateway that ignores mob_id", async () => {
    // Such a gateway would bind the host to its own mob: the named handle
    // refuses before it sends.
    const { handle, sent } = scripted(ANSWERS, { mobId: "mob-b" });
    const error = await rejection(handle.bindHost(DESCRIPTOR));
    assert.ok(error instanceof CapabilityUnavailableError);
    assert.deepEqual(
      sent.map((request) => request.method),
      ["meta/capabilities"],
    );
    assert.equal(JSON.stringify(sent).includes(TOKEN), false);
  });

  it("answer the listing typed, host by host", async () => {
    const { handle } = scripted(ANSWERS);
    const [bound, requested] = await handle.hosts();

    assert.deepEqual(bound, {
      hostId: HOST_ID,
      bindPhase: "bound",
      bound: true,
      materializedMemberCount: 2,
      endpoint: "tcp://127.0.0.1:4300",
      authorityEpoch: 3,
      capabilities: {
        protocolMin: 4,
        protocolMax: 4,
        engineVersion: "0.9.22",
        durableSessions: true,
        autonomousMembers: true,
        hardCancelMember: true,
        trackedInputCancel: true,
        memoryStore: false,
        mcp: true,
        approvalForwarding: false,
        resolvableProviders: ["anthropic", "openai"],
        liveEndpoint: null,
      },
      controlReachability: "reachable",
      lastSeenMs: 120,
      freshnessReason: "host_status",
    });
    // A host that is not bound holds none of the facts a bind commits, and
    // nothing was observed of it: each is absent, not an empty value.
    assert.deepEqual(requested, {
      hostId: "ed25519:host-b",
      bindPhase: "requested",
      bound: false,
      materializedMemberCount: 0,
      endpoint: null,
      authorityEpoch: null,
      capabilities: null,
      controlReachability: null,
      lastSeenMs: null,
      freshnessReason: null,
    });
  });

  it("answer a mob without hosts with an empty list", async () => {
    const { handle } = scripted({ "meta/mob_hosts/list": { result: { hosts: [] } } });
    assert.deepEqual(await handle.hosts(), []);
  });

  it("answer a bind and a revoke typed", async () => {
    const { handle } = scripted(ANSWERS);
    const bound = await handle.bindHost(DESCRIPTOR);
    assert.equal(bound.hostId, HOST_ID);
    assert.equal(bound.authorityEpoch, 3);
    assert.deepEqual(bound.capabilities, parseMobHostCapabilities(CAPABILITIES));

    const revoked = await handle.revokeHost(HOST_ID);
    assert.deepEqual(revoked, { hostId: HOST_ID, releasedMembers: ["worker-1", "worker-2"] });
  });

  it("keep a phase or a provider this SDK does not know", () => {
    const host = parseMobHostStatus({
      ...BOUND_HOST,
      bind_phase: "rebinding",
      control_reachability: "degraded",
    });
    assert.equal(host.bindPhase, "rebinding");
    assert.equal(host.bound, false);
    assert.equal(host.controlReachability, "degraded");
    const capabilities = parseMobHostCapabilities({
      ...CAPABILITIES,
      resolvable_providers: ["a-later-provider"],
      a_later_flag: true,
    });
    assert.deepEqual(capabilities.resolvableProviders, ["a-later-provider"]);
  });

  it("read a host that states no tracked cancel as having none", () => {
    const { tracked_input_cancel: _cancel, resolvable_providers: _providers, ...stated } =
      CAPABILITIES;
    const capabilities = parseMobHostCapabilities({ ...stated, live_endpoint: "ws://127.0.0.1:1" });
    assert.equal(capabilities.trackedInputCancel, false);
    assert.deepEqual(capabilities.resolvableProviders, []);
    assert.equal(capabilities.liveEndpoint, "ws://127.0.0.1:1");
  });

  it("read a declared member work orders, and none from a host that states none", () => {
    // A member host states the member only when its operator declared it. A
    // host that states nothing is read exactly as before: the reading holds
    // no such member. The member is read by name, so that this row runs
    // against a reader that does not know it yet.
    const memberWorkOrders = (reading: unknown): unknown =>
      Reflect.get(reading as object, "memberWorkOrders");
    const undeclared = parseMobHostCapabilities(CAPABILITIES);
    assert.equal(Object.hasOwn(undeclared, "memberWorkOrders"), false);

    const declared = { ...CAPABILITIES, member_work_orders: true };
    assert.equal(memberWorkOrders(parseMobHostCapabilities(declared)), true);
    const host = parseMobHostStatus({ ...BOUND_HOST, capabilities: declared });
    assert.equal(host.bound, true);
    assert.equal(memberWorkOrders(host.capabilities), true);

    assert.throws(
      () => parseMobHostCapabilities({ ...CAPABILITIES, member_work_orders: "yes" }),
      ContractMismatchError,
    );
  });

  it("read a host whose engine version is empty", () => {
    // The wire states only that the version is a string. A host that reports
    // an empty one is read with it, so that one such host does not turn the
    // whole listing into a contract mismatch; a version that is no string
    // is one.
    const capabilities = parseMobHostCapabilities({ ...CAPABILITIES, engine_version: "" });
    assert.equal(capabilities.engineVersion, "");
    const host = parseMobHostStatus({
      ...BOUND_HOST,
      capabilities: { ...CAPABILITIES, engine_version: "" },
    });
    assert.equal(host.bound, true);
    assert.equal(host.capabilities?.engineVersion, "");
    assert.throws(
      () => parseMobHostCapabilities({ ...CAPABILITIES, engine_version: 9 }),
      ContractMismatchError,
    );
  });

  it("refuse a listing this SDK cannot read as a contract mismatch", async () => {
    // Never a mob without hosts, and never a host without its facts.
    for (const answer of [
      null,
      {},
      { hosts: null },
      { hosts: [{ host_id: HOST_ID }] },
      { hosts: [{ ...REQUESTED_HOST, host_id: "" }] },
      { hosts: [{ ...REQUESTED_HOST, materialized_member_count: "0" }] },
      { hosts: [{ ...BOUND_HOST, authority_epoch: true }] },
      { hosts: [{ ...BOUND_HOST, capabilities: { protocol_min: 4 } }] },
      { hosts: [{ ...BOUND_HOST, endpoint: 7 }] },
    ]) {
      const { handle } = scripted({ "meta/mob_hosts/list": { result: answer } });
      const error = await rejection(handle.hosts());
      assert.ok(error instanceof ContractMismatchError, JSON.stringify(answer));
    }
  });

  it("refuse a bind or revoke answer this SDK cannot read as a contract mismatch", async () => {
    const cases: Array<[string, unknown]> = [
      ["meta/mob_hosts/bind", {}],
      ["meta/mob_hosts/bind", { ...BIND_ANSWER, capabilities: null }],
      ["meta/mob_hosts/bind", { ...BIND_ANSWER, authority_epoch: -1 }],
      ["meta/mob_hosts/revoke", {}],
      ["meta/mob_hosts/revoke", { host_id: HOST_ID }],
      ["meta/mob_hosts/revoke", { host_id: HOST_ID, released_members: [7] }],
    ];
    for (const [method, answer] of cases) {
      const { handle } = scripted({ [method]: { result: answer } });
      const error = await rejection(
        method.endsWith("/bind") ? handle.bindHost(DESCRIPTOR) : handle.revokeHost(HOST_ID),
      );
      assert.ok(error instanceof ContractMismatchError, `${method} ${JSON.stringify(answer)}`);
      assert.equal(String(error).includes(TOKEN), false);
    }
  });

  it("throw a candidate launch's refusal typed", async () => {
    const refusal: Reply = {
      error: {
        code: -32047,
        message: "meta/mob_hosts/bind is refused: this gateway is a candidate launch",
        data: { kind: "candidate_launch" },
      },
    };
    const { handle, sent } = scripted({
      "meta/mob_hosts/bind": refusal,
      "meta/mob_hosts/revoke": refusal,
      "meta/mob_hosts/list": { result: { hosts: [] } },
    });
    for (const call of [() => handle.bindHost(DESCRIPTOR), () => handle.revokeHost(HOST_ID)]) {
      const error = await rejection(call());
      assert.ok(error instanceof AnnouncementRefusedError);
      assert.equal(error.code, -32047);
      assert.equal(error.kind, "candidate_launch");
      assert.deepEqual(error.data, { kind: "candidate_launch" });
    }
    // The listing is a read: a candidate serves it.
    assert.deepEqual(await handle.hosts(), []);
    assert.deepEqual(
      sent.map((request) => request.method),
      ["meta/mob_hosts/bind", "meta/mob_hosts/revoke", "meta/mob_hosts/list"],
    );
  });

  it("throw a refusal of the mob with the code and data it came with", async () => {
    const refusals: Array<[number, Record<string, unknown> | undefined]> = [
      // A caller without the mob's host scope.
      [-32025, { required: "admin_host", presented: ["list"] }],
      // A host whose address took no connection: nothing was sent to it.
      [-32026, { host: HOST_ID }],
      // A request the mob could not send within its wait: nothing was sent,
      // and this shape names no host.
      [-32026, { timeout_ms: 60000 }],
      // A host that has since ended the binding the mob's entry names.
      [-32028, {}],
      // A host that refused the proof made from the token: no data.
      [-32602, undefined],
      // A mob this gateway does not serve.
      [
        -32602,
        { kind: "foreign_mob_target", requested_mob_id: "mob-z", gateway_mob_id: "mob-a" },
      ],
    ];
    for (const [code, data] of refusals) {
      const refusal: Reply = {
        error: data === undefined ? { code, message: "refused" } : { code, message: "refused", data },
      };
      const { handle } = scripted({
        "meta/mob_hosts/bind": refusal,
        "meta/mob_hosts/revoke": refusal,
      });
      for (const call of [() => handle.bindHost(DESCRIPTOR), () => handle.revokeHost(HOST_ID)]) {
        const error = await rejection(call());
        assert.ok(error instanceof RpcError);
        assert.equal(error.code, code);
        assert.deepEqual(error.data, data);
        // A refusal is no unknown outcome.
        assert.equal(error instanceof MobHostOutcomeUncertainError, false);
      }
    }
  });

  /**
   * What a gateway answers for a command that was sent to a member host and
   * whose outcome is not known.
   */
  const uncertain = (command: string): Record<string, unknown> => ({
    code: -32602,
    message: `${command} outcome for host '${HOST_ID}' is uncertain after request send: peer delivery acknowledgement was not observed`,
    data: {
      kind: "mob_host_command_outcome_uncertain",
      command,
      host_id: HOST_ID,
      cause: "peer delivery acknowledgement was not observed",
      cause_data: null,
      actor_stopped: true,
    },
  });

  it("throw an outcome that is not known as its own error", async () => {
    // A bind or a revoke that was sent and not settled is no refusal: the
    // SDK's error says which command, for which host, and that the mob
    // stopped.
    const { handle } = scripted({
      "meta/mob_hosts/bind": { error: uncertain("bind_host") },
      "meta/mob_hosts/revoke": { error: uncertain("revoke_host") },
    });
    const calls: Array<[Promise<unknown>, string]> = [
      [handle.bindHost(DESCRIPTOR), "bind_host"],
      [handle.revokeHost(HOST_ID), "revoke_host"],
    ];
    for (const [call, command] of calls) {
      const error = await rejection(call);
      assert.ok(error instanceof MobHostOutcomeUncertainError);
      assert.ok(error instanceof RpcError);
      assert.equal(error.code, -32602);
      assert.deepEqual([error.command, error.hostId, error.actorStopped], [command, HOST_ID, true]);
      assert.deepEqual(error.data, uncertain(command).data);
      assert.equal(String(error).includes(TOKEN), false);
      assert.equal(held(error).includes(TOKEN), false);
    }
  });

  it("take only the code with the kind for an unknown outcome", async () => {
    const others: Array<Record<string, unknown>> = [
      // The kind under another code is not this error.
      { code: -32603, message: "x", data: { kind: "mob_host_command_outcome_uncertain" } },
      // Another kind under the code is not this error.
      { code: -32602, message: "x", data: { kind: "mob_durability_fail_stop" } },
      // The text alone says nothing to the SDK.
      { code: -32602, message: "BindHost outcome for host 'h' is uncertain after request send" },
    ];
    for (const other of others) {
      const { handle } = scripted({ "meta/mob_hosts/bind": { error: other } });
      const error = await rejection(handle.bindHost(DESCRIPTOR));
      assert.ok(error instanceof RpcError);
      assert.equal(error instanceof MobHostOutcomeUncertainError, false);
    }
  });

  it("read of an unknown outcome what the gateway sent and no more", () => {
    // Members the gateway did not send are not made up, and a command this
    // SDK does not know is kept as it came.
    const bare = new MobHostOutcomeUncertainError("x", "", "", {
      kind: MOB_HOST_OUTCOME_UNCERTAIN_KIND,
    });
    assert.deepEqual([bare.command, bare.hostId, bare.actorStopped], [null, null, false]);
    const newer = new MobHostOutcomeUncertainError("x", "", "", {
      kind: MOB_HOST_OUTCOME_UNCERTAIN_KIND,
      command: "probe_host",
      host_id: 7,
      actor_stopped: "yes",
    });
    assert.deepEqual([newer.command, newer.hostId, newer.actorStopped], ["probe_host", null, false]);
    assert.equal(MOB_HOST_OUTCOME_UNCERTAIN_KIND, "mob_host_command_outcome_uncertain");
    assert.equal(sdk.MobHostOutcomeUncertainError, MobHostOutcomeUncertainError);
    assert.equal(sdk.MOB_HOST_OUTCOME_UNCERTAIN_KIND, MOB_HOST_OUTCOME_UNCERTAIN_KIND);
  });

  it("wait longer for a bind and a revoke than the gateway waits for the host", async () => {
    // The gateway waits for the member host before it answers: up to a
    // minute for a bind and up to two for a revoke. The transport is told to
    // wait longer than either, on both handles alike, and the listing keeps
    // the transport's own wait.
    for (const options of [{}, { mobId: "mob-b", features: ["mob_addressing"] }]) {
      const { handle, sent, waits } = scripted(ANSWERS, options);
      await handle.hosts();
      await handle.bindHost(DESCRIPTOR);
      await handle.revokeHost(HOST_ID);
      const given = Object.fromEntries(
        sent
          .map((request, index) => [request.method, waits[index]] as const)
          .filter(([method]) => method.startsWith("meta/mob_hosts/")),
      );
      assert.deepEqual(given, {
        "meta/mob_hosts/list": undefined,
        "meta/mob_hosts/bind": 90_000,
        "meta/mob_hosts/revoke": 150_000,
      });
      assert.ok((given["meta/mob_hosts/bind"] ?? 0) > 60_000);
      assert.ok((given["meta/mob_hosts/revoke"] ?? 0) > 120_000);
    }

    // A transport configured to wait longer than that keeps its own wait.
    {
      const { handle, waits, transport } = scripted(ANSWERS);
      transport.requestTimeoutMs = 300_000;
      await handle.bindHost(DESCRIPTOR);
      await handle.revokeHost(HOST_ID);
      assert.deepEqual(waits, [300_000, 300_000]);
    }

    // One configured between the two keeps its own wait for the bind and the
    // longer one for the revoke.
    {
      const { handle, waits, transport } = scripted(ANSWERS);
      transport.requestTimeoutMs = 120_000;
      await handle.bindHost(DESCRIPTOR);
      await handle.revokeHost(HOST_ID);
      assert.deepEqual(waits, [120_000, 150_000]);
    }
  });

  it("send the bootstrap token once and keep it nowhere", async () => {
    const { handle, rt, sent, transport } = scripted(ANSWERS);
    const given = JSON.parse(JSON.stringify(DESCRIPTOR)) as Record<string, unknown>;
    let bound: unknown;
    const lines = await written(async () => {
      bound = await handle.bindHost(given);
      await handle.hosts();
      await handle.revokeHost(HOST_ID);
    });

    // Sent once: in the bind request and in no other.
    assert.deepEqual(
      sent.filter((request) => JSON.stringify(request.params).includes(TOKEN)).map((r) => r.method),
      ["meta/mob_hosts/bind"],
    );
    // Kept nowhere: not on the handle, not on the runtime, not on the
    // transport, not in the answer as the SDK returns it; and the caller's
    // own object is left as it was. Nothing was written of it either.
    for (const holder of [handle, rt, transport, Object(bound)]) {
      assert.equal(held(holder).includes(TOKEN), false);
    }
    assert.deepEqual(given, DESCRIPTOR);
    assert.equal(lines.includes(TOKEN), false);
  });

  it("keep the token out of the error a refused bind rejects with", async () => {
    const errors: Array<Record<string, unknown>> = [
      { code: -32602, message: "Invalid params for meta/mob_hosts/bind: expected {descriptor}" },
      { code: -32026, message: "host did not answer", data: { timeout_ms: 60000 } },
      { code: -32047, message: "refused", data: { kind: "candidate_launch" } },
    ];
    for (const refusal of errors) {
      const { handle, rt } = scripted({ "meta/mob_hosts/bind": { error: refusal } });
      let error: unknown;
      const lines = await written(async () => {
        error = await rejection(handle.bindHost(DESCRIPTOR));
      });
      assert.ok(error instanceof RpcError);
      assert.equal(String(error).includes(TOKEN), false);
      assert.equal(JSON.stringify(error).includes(TOKEN), false);
      assert.equal((error.stack ?? "").includes(TOKEN), false);
      assert.equal(held(error).includes(TOKEN), false);
      assert.equal(held(handle).includes(TOKEN), false);
      assert.equal(held(rt).includes(TOKEN), false);
      assert.equal(lines.includes(TOKEN), false);
    }
  });

  it("refuse a descriptor that is no object without a word of it", async () => {
    // The file's text is not the descriptor: it is refused before anything
    // is sent, and the refusal quotes nothing of what it was given.
    for (const descriptor of [JSON.stringify(DESCRIPTOR), [DESCRIPTOR], null, undefined]) {
      const { handle, sent } = scripted(ANSWERS);
      const error = await rejection(
        handle.bindHost(descriptor as unknown as Record<string, unknown>),
      );
      assert.ok(error instanceof TypeError);
      assert.equal(String(error).includes(TOKEN), false);
      assert.deepEqual(sent, []);
    }
  });

  it("take a host's id for a revoke", async () => {
    for (const hostId of ["", null, 7, ["host-a"]]) {
      const { handle, sent } = scripted(ANSWERS);
      const error = await rejection(handle.revokeHost(hostId as unknown as string));
      assert.ok(error instanceof TypeError);
      assert.deepEqual(sent, []);
    }
  });

  it("export the readers of the answers", () => {
    for (const name of [
      "parseMobHosts",
      "parseMobHostStatus",
      "parseMobHostCapabilities",
      "parseMobBindHostResult",
      "parseMobRevokeHostResult",
    ]) {
      assert.equal(typeof (sdk as Record<string, unknown>)[name], "function", name);
    }
  });
});
