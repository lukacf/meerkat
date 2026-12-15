/**
 * The long-term agent calls against a real gateway.
 *
 * `identities.test.ts` pins the SDK's reading of the wire on a scripted
 * transport. These rows run the same calls through the shipping path,
 * TypeScript SDK -> rpc_gateway -> Meta, so the SDK and the host methods
 * cannot drift apart unnoticed: the request types refuse an unknown member,
 * so each call that answers here is spelled as the gateway reads it.
 *
 * They run when META_RPC_GATEWAY_BIN names a built rpc_gateway, and make no
 * model call: an agent a create commits is dormant, no row sends a first
 * message, and no row delivers anything.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import {
  IDENTITY_REFUSAL_KINDS,
  INSTRUCTION_OUTCOME_KINDS,
  IdentityRefusedError,
  Meta,
  RpcError,
  parseIdentityStatus,
} from "../src/index.js";
import type { IdentitiesHandle, IdentityDone, MetaRuntime, MobHandle } from "../src/index.js";

import { enterOwnHomes } from "./own-homes.js";

const gatewayBin = process.env.META_RPC_GATEWAY_BIN;
const skip = !gatewayBin && "META_RPC_GATEWAY_BIN is not set";

const MOB_TOML = `[mob]
id = "identity-family-typescript"

[profiles.researcher]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.researcher.tools]
comms = true

[profiles.writer]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.writer.tools]
comms = true
`;

// The host on the stdio surface may make every change a rule may allow
// without a person (an authority change always needs one).
const HOST_MAY_CHANGE_AGENTS = {
  enabled: true,
  approval: {
    rules: [
      {
        change: [
          "create",
          "descriptive",
          "capability",
          "peers",
          "profile",
          "archive",
          "remove",
          "adopt",
        ],
        requester: { kind: "host", surface: "rpc" },
        outcome: { kind: "allow" },
      },
    ],
  },
  // Which peers an agent may list; the default is deny.
  peers: { default: "allow" },
};

// A person decides every create the host asks for on the stdio surface.
const A_PERSON_DECIDES_A_CREATE = {
  enabled: true,
  approval: {
    rules: [
      {
        change: ["create"],
        requester: { kind: "host", surface: "rpc" },
        outcome: { kind: "require_approval", approver: { id: "owner" } },
      },
    ],
  },
  peers: { default: "allow" },
};

// The host prepares every new agent of the profile `writer` before its first
// use.
const THE_HOST_PREPARES_WRITERS = {
  ...HOST_MAY_CHANGE_AGENTS,
  preparation: { writer: { mode: "required" } },
};

// A person decides every descriptive change (a display name, for one) the
// host asks for; the host may make the other changes by itself.
const A_PERSON_DECIDES_A_DESCRIPTIVE_CHANGE = {
  enabled: true,
  approval: {
    rules: [
      {
        change: ["descriptive"],
        requester: { kind: "host", surface: "rpc" },
        outcome: { kind: "require_approval", approver: { id: "owner" } },
      },
      {
        change: ["create", "capability", "peers", "profile", "archive", "remove", "adopt"],
        requester: { kind: "host", surface: "rpc" },
        outcome: { kind: "allow" },
      },
    ],
  },
  peers: { default: "allow" },
};

// The agents the host's configuration declares: one, `scout`.
const roster = {
  async roster() {
    return [
      {
        identity: "scout",
        profile: "researcher",
        addressability: "addressable",
        displayName: "Scout",
        labels: {},
        context: null,
        additionalInstructions: ["Find sources."],
        runtimeModeOverride: "turn_driven",
      },
    ];
  },
};

async function withGateway<T>(
  run: (
    identities: IdentitiesHandle,
    rpc: (m: string, p: unknown) => Promise<unknown>,
    mob: MobHandle,
    runtime: MetaRuntime,
  ) => Promise<T>,
  policy: Record<string, unknown> | null = HOST_MAY_CHANGE_AGENTS,
  // Whether the gateway's Console answers a caller that is not signed in.
  // It refuses one unless the host opens it.
  openConsole = false,
  stateDir?: string,
): Promise<T> {
  const dir = mkdtempSync(join(tmpdir(), "meta-identities-"));
  // The gateway takes this process's environment when the runtime is built.
  // It gets homes under the row's directory, so that it writes nothing under
  // the caller's home.
  const leaveOwnHomes = enterOwnHomes(dir);
  try {
    const mobToml = join(dir, "mob.toml");
    writeFileSync(mobToml, MOB_TOML);
    let builder = Meta.builder()
      .gateway(gatewayBin as string)
      .mob(mobToml)
      .persistentState(stateDir ?? join(dir, "state"))
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      .rosterProvider(roster as any);
    if (policy !== null) builder = builder.identityCreation(policy);
    if (openConsole) builder = builder.consoleAuthRequired(false);
    const runtime = await builder.build();
    try {
      return await run(
        runtime.identities,
        (method, params) => runtime._rpc(method, params as Record<string, unknown>),
        runtime.mobHandle(),
        runtime,
      );
    } finally {
      await runtime.shutdown();
    }
  } finally {
    leaveOwnHomes();
    rmSync(dir, { recursive: true, force: true });
  }
}

/** Restart the gateway on the same state, with a fresh policy on each launch. */
async function withModelGateways(
  run: (launch: <T>(
    choices: string[],
    read: (identities: IdentitiesHandle) => Promise<T>,
  ) => Promise<T>) => Promise<void>,
): Promise<void> {
  const state = mkdtempSync(join(tmpdir(), "meta-identity-models-"));
  try {
    await run((choices, read) => withGateway(
      read,
      { ...HOST_MAY_CHANGE_AGENTS, model_choices: { writer: choices } },
      false,
      state,
    ));
  } finally {
    rmSync(state, { recursive: true, force: true });
  }
}

async function refusedBy(promise: Promise<unknown>): Promise<IdentityRefusedError> {
  try {
    await promise;
  } catch (error) {
    assert.ok(error instanceof IdentityRefusedError, String(error));
    return error;
  }
  throw new Error("expected a refusal");
}

/** What `read` answers once `settled` holds of it, read again for at most ten seconds. */
async function eventually<T>(read: () => Promise<T>, settled: (value: T) => boolean): Promise<T> {
  const deadline = Date.now() + 10_000;
  for (;;) {
    const value = await read();
    if (settled(value) || Date.now() >= deadline) return value;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
}

/** Create `name` and return its spec digest. */
async function created(identities: IdentitiesHandle, name = "editor"): Promise<string> {
  const outcome = await identities.create(
    [{ name, profile: "writer", instructions: ["Edit for clarity."] }],
    { requestId: `create-${name}` },
  );
  assert.ok(outcome.outcome === "done", JSON.stringify(outcome));
  assert.deepEqual(outcome.agents.map((agent) => agent.name), [name]);
  const digest = outcome.agents[0].specDigest;
  assert.ok(digest !== null && digest.startsWith("sha256:"));
  return digest;
}

/**
 * Run `run` on a gateway over `dir`'s state whose configuration declares
 * `scout` with the labels `configuration` holds whenever the roster is
 * read: a row changes them to stand for an edit of a running host's
 * configuration. Its console takes this process's reads, so a row reads
 * what a console is sent.
 */
async function declaring<T>(
  dir: string,
  configuration: { labels: Record<string, string> },
  run: (runtime: MetaRuntime) => Promise<T>,
): Promise<T> {
  const mobToml = join(dir, "mob.toml");
  writeFileSync(mobToml, MOB_TOML);
  const provider = {
    async roster() {
      return [
        {
          identity: "scout",
          profile: "researcher",
          addressability: "addressable",
          displayName: "Scout",
          labels: { ...configuration.labels },
          context: null,
          additionalInstructions: [],
          runtimeModeOverride: "turn_driven",
        },
      ];
    },
  };
  const runtime = await Meta.builder()
    .gateway(gatewayBin as string)
    .mob(mobToml)
    .persistentState(join(dir, "state"))
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    .rosterProvider(provider as any)
    .identityCreation(HOST_MAY_CHANGE_AGENTS)
    .consoleAuthRequired(false)
    .build();
  try {
    return await run(runtime);
  } finally {
    await runtime.shutdown();
  }
}

/** `labels` under `keys`; a key the labels do not hold reads `null`. */
function labelsUnder(
  labels: Readonly<Record<string, unknown>> | null | undefined,
  keys: readonly string[],
): Record<string, string | null> {
  return Object.fromEntries(
    keys.map((key) => {
      const value = labels?.[key];
      return [key, typeof value === "string" ? value : null];
    }),
  );
}

/**
 * `name`'s labels under the keys of `declared` as each stock read answers
 * them: its record, the mob's member and the row a console's sidebar is
 * sent, and with them the group that row files the agent under. A member
 * also carries labels the gateway sets itself (its profile's name, for
 * one), so only the declared keys are read. A read that does not list the
 * agent answers `null`.
 */
async function labelsByRead(
  runtime: MetaRuntime,
  name: string,
  declared: Record<string, string>,
): Promise<Record<string, Record<string, string | null> | null>> {
  const keys = Object.keys(declared);
  const record = await runtime.identities.get(name);
  const member = (await runtime.mobHandle().listMembers()).find(
    (entry) => entry.agentIdentity === name,
  );
  const response = await fetch(`${runtime.rustHttpBaseUrl}/console/experience`);
  assert.equal(response.status, 200, "the console's first snapshot is served");
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const experience = (await response.json()) as any;
  const rows: Array<Record<string, unknown>> = experience.agent_sidebar.live_snapshot.agents;
  const row = rows.find((entry) => entry.identity === name);
  return {
    record: labelsUnder(record.labels, keys),
    member: member ? labelsUnder(member.labels, keys) : null,
    "sidebar row": row
      ? labelsUnder(row.labels as Record<string, unknown>, keys)
      : null,
    "sidebar group": row ? { group: typeof row.group === "string" ? row.group : null } : null,
  };
}

/** What {@link labelsByRead} answers of an agent every read knows under
 * the labels `declared`. */
function everyRead(
  declared: Record<string, string>,
): Record<string, Record<string, string | null>> {
  return {
    record: { ...declared },
    member: { ...declared },
    "sidebar row": { ...declared },
    "sidebar group": { group: declared.group },
  };
}

/**
 * What each read answers of `name` once all of them answer `declared`, or
 * what they answer when `withinMs` have passed: a console's rows follow the
 * mob's members a moment behind.
 */
async function settled(
  runtime: MetaRuntime,
  name: string,
  declared: Record<string, string>,
  withinMs = 20_000,
): Promise<Record<string, Record<string, string | null> | null>> {
  const deadline = Date.now() + withinMs;
  for (;;) {
    const reads = await labelsByRead(runtime, name, declared);
    try {
      assert.deepEqual(reads, everyRead(declared));
      return reads;
    } catch (error) {
      if (!(error instanceof assert.AssertionError)) throw error;
      if (Date.now() >= deadline) return reads;
    }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
}

describe("identity family on a real gateway", () => {
  it("list names every agent the same way", { skip }, async () => {
    await withGateway(async (identities) => {
      await created(identities);
      const page = await identities.list();
      const byName = new Map(page.agents.map((agent) => [agent.name, agent]));
      assert.deepEqual([...byName.keys()].sort(), ["editor", "scout"]);
      for (const agent of byName.values()) {
        assert.ok(agent.specDigest.startsWith("sha256:"));
        assert.equal(agent.archived, false);
        assert.equal(typeof agent.readiness, "string");
      }
      assert.equal(byName.get("scout")?.profile, "researcher");
      assert.equal(byName.get("editor")?.profile, "writer");
      const only = await identities.list({ profile: "writer" });
      assert.deepEqual(only.agents.map((agent) => agent.name), ["editor"]);
    });
  });

  it("an agent without a display name has none", { skip }, async () => {
    // The wire leaves `display_name` out for an agent that has none: it is
    // never the agent's name in its place.
    await withGateway(async (identities) => {
      await created(identities);
      assert.equal((await identities.get("editor")).displayName, null);
      const listed = new Map((await identities.list()).agents.map((agent) => [agent.name, agent]));
      assert.equal(listed.get("editor")?.displayName, null);
      assert.equal(listed.get("scout")?.displayName, "Scout");
      const peers = new Map((await identities.directory()).peers.map((peer) => [peer.name, peer]));
      assert.equal(peers.get("editor")?.displayName, null);
      assert.equal(peers.get("scout")?.displayName, "Scout");
    });
  });

  it("get reads one agent in full", { skip }, async () => {
    await withGateway(async (identities) => {
      const record = await identities.get("scout");
      assert.equal(record.name, "scout");
      assert.equal(record.profile, "researcher");
      assert.equal(record.displayName, "Scout");
      assert.deepEqual(record.instructions, ["Find sources."]);
      const listed = (await identities.list()).agents.find((agent) => agent.name === "scout");
      assert.equal(listed?.specDigest, record.specDigest);

      const refused = await refusedBy(identities.get("nobody"));
      assert.equal(refused.kind, "identity_unknown");
      assert.equal(refused.knownKind, true);
    });
  });

  it("adopt releases a configured agent, and replays", { skip }, async () => {
    await withGateway(async (identities) => {
      const record = await identities.get("scout");
      const digest = record.specDigest;

      // Declared by configuration: a run-time change is refused until it is adopted.
      const before = await refusedBy(
        identities.update("scout", {
          expectedSpecDigest: digest,
          requestId: "update-before-adopt",
          set: { displayName: "Scout II" },
        }),
      );
      assert.equal(before.kind, "owner_read_only");

      const adopted = await identities.adopt("scout", {
        expectedSpecDigest: digest,
        requestId: "adopt-scout",
      });
      assert.ok(adopted.outcome === "done", JSON.stringify(adopted));
      assert.deepEqual(adopted.agents.map((agent) => agent.name), ["scout"]);
      // One spec digest on every surface; an adoption does not change it.
      assert.equal(adopted.agents[0].specDigest, digest);
      assert.equal((await identities.get("scout")).specDigest, digest);

      // The same id and request return the same state.
      assert.deepEqual(
        await identities.adopt("scout", { expectedSpecDigest: digest, requestId: "adopt-scout" }),
        adopted,
      );

      // From now on it is changed at run time.
      const updated = await identities.update("scout", {
        expectedSpecDigest: digest,
        requestId: "update-after-adopt",
        set: { displayName: "Scout II" },
      });
      assert.equal(updated.outcome, "done");
      assert.equal((await identities.get("scout")).displayName, "Scout II");
    });
  });

  it("operation reads a change by either name", { skip }, async () => {
    await withGateway(async (identities) => {
      const record = await identities.get("scout");
      const adopted = await identities.adopt("scout", {
        expectedSpecDigest: record.specDigest,
        requestId: "adopt-scout",
      });
      assert.ok(adopted.outcome === "done");
      assert.deepEqual(await identities.operation({ requestId: "adopt-scout" }), adopted);
      assert.deepEqual(
        await identities.operation({ operationId: adopted.operationId }),
        adopted,
      );
      const unknown = await identities.operation({ requestId: "never-asked" });
      assert.ok(unknown.outcome === "unknown");
      assert.ok(unknown.operationId.length > 0);
    });
  });

  it("create commits a dormant agent", { skip }, async () => {
    await withGateway(async (identities) => {
      const outcome = await identities.create(
        [
          {
            name: "editor",
            profile: "writer",
            displayName: "Editor",
            instructions: ["Edit for clarity."],
            context: { desk: "features" },
            labels: { area: "features" },
            peers: ["scout"],
          },
          { name: "proofreader", profile: "writer", peers: ["editor"] },
        ],
        { requestId: "create-desk" },
      );
      assert.ok(outcome.outcome === "done", JSON.stringify(outcome));
      assert.deepEqual(outcome.agents.map((agent) => agent.name), ["editor", "proofreader"]);
      for (const agent of outcome.agents) {
        assert.equal(agent.seat, "seated");
        assert.ok(agent.specDigest?.startsWith("sha256:"));
      }
      const record = await identities.get("editor");
      assert.equal(record.displayName, "Editor");
      assert.deepEqual(record.instructions, ["Edit for clarity."]);
      assert.deepEqual(record.context, { desk: "features" });
      assert.equal(record.labels.area, "features");
      assert.deepEqual(record.peers, ["scout"]);
      assert.equal(record.specDigest, outcome.agents[0].specDigest);

      // A name is taken once: by an agent of the mob, or by another agent
      // of the same create. Either way the refusal names the agent of the
      // request whose name it is.
      const taken = await refusedBy(
        identities.create([{ name: "editor", profile: "writer" }], { requestId: "create-again" }),
      );
      assert.equal(taken.kind, "name_taken");
      assert.equal(taken.field, "agents[0].name");
      assert.equal(taken.details.by, "identity");
      const twins = await refusedBy(
        identities.create(
          [
            { name: "twin", profile: "writer" },
            { name: "twin", profile: "writer" },
          ],
          { requestId: "create-twins" },
        ),
      );
      assert.equal(twins.kind, "name_taken");
      assert.equal(twins.field, "agents[1].name");
    });
  });

  it("update changes an agent and says when instructions apply", { skip }, async () => {
    await withGateway(async (identities) => {
      const digest = await created(identities);
      const updated = await identities.update("editor", {
        expectedSpecDigest: digest,
        requestId: "update-editor",
        set: {
          displayName: "Chief editor",
          instructions: ["Edit for clarity.", "Keep the author's voice."],
          labels: { area: "features" },
        },
      });
      assert.ok(updated.outcome === "done", JSON.stringify(updated));
      const agent = updated.agents[0];
      assert.notEqual(agent.specDigest, digest);
      // An update that names `set.instructions` answers what became of the
      // instructions change, as one of the closed kinds.
      assert.ok(agent.instructions !== null);
      assert.ok(
        (INSTRUCTION_OUTCOME_KINDS as readonly string[]).includes(agent.instructions.kind),
      );
      const record = await identities.get("editor");
      assert.equal(record.displayName, "Chief editor");
      assert.deepEqual(record.instructions, ["Edit for clarity.", "Keep the author's voice."]);
      assert.equal(record.labels.area, "features");
      assert.equal(record.specDigest, agent.specDigest);

      // The spec the caller read is no longer the current one.
      const stale = await refusedBy(
        identities.update("editor", {
          expectedSpecDigest: digest,
          requestId: "update-stale",
          set: { displayName: "Editor" },
        }),
      );
      assert.equal(stale.kind, "stale_spec");
      assert.equal(stale.details.current_digest, agent.specDigest);
    });
  });

  // Read the independent presentation group and legacy label after each change.
  it("a display group is the label group wherever the agent is read", { skip }, async () => {
    await withGateway(async (identities, _rpc, mob, runtime) => {
      const read = async () => {
        const record = await identities.get("editor");
        const summary = (await identities.list()).agents.find((agent) => agent.name === "editor");
        assert.ok(summary);
        assert.equal(summary.presentationGroup, record.presentationGroup);
        const member = (await mob.listMembers()).find((one) => one.agentIdentity === "editor");
        assert.ok(member !== undefined, "the agent has a member in the mob");
        // The roster can briefly predate the last update.
        const listed = await eventually(
          async () => (await runtime.listIdentities()).find((one) => one.identity === "editor"),
          (one) =>
            one !== undefined &&
            one.presentationGroup === record.presentationGroup &&
            one.labels.group === record.labels.group &&
            one.labels.area === record.labels.area,
        );
        assert.ok(listed, "the Console lists the editor");
        return {
          consolePresentationGroup: listed.presentationGroup,
          console: listed.labels.group,
          displayGroup: record.displayGroup,
          presentationGroup: record.presentationGroup,
          record: record.labels.group,
          member: member.labels.group,
          area: [record.labels.area, member.labels.area, listed.labels.area],
        };
      };
      const everywhere = (group: string | undefined, presentationGroup?: string) => ({
        presentationGroup,
        consolePresentationGroup: presentationGroup,
        console: group,
        displayGroup: group,
        record: group,
        member: group,
        // The agent's other label is kept through every change.
        area: ["features", "features", "features"],
      });
      const digestOf = (outcome: { agents: readonly { specDigest: string | null }[] }): string => {
        const digest = outcome.agents[0].specDigest;
        assert.ok(digest !== null);
        return digest;
      };

      const createdAgent = await identities.create(
        [{
          name: "editor",
          profile: "writer",
          labels: { area: "features" },
          displayGroup: " Review ",
          presentationGroup: " Editorial ",
        }],
        { requestId: "create-editor" },
      );
      assert.ok(createdAgent.outcome === "done", JSON.stringify(createdAgent));
      assert.deepEqual(await read(), everywhere("Review", "Editorial"));

      const updated = await identities.update("editor", {
        expectedSpecDigest: digestOf(createdAgent),
        requestId: "group-set",
        set: { displayGroup: "Desk" },
      });
      assert.ok(updated.outcome === "done", JSON.stringify(updated));
      assert.deepEqual(await read(), everywhere("Desk", "Editorial"));

      const regrouped = await identities.update("editor", {
        expectedSpecDigest: digestOf(updated),
        requestId: "presentation-set",
        set: { presentationGroup: " News " },
      });
      assert.ok(regrouped.outcome === "done", JSON.stringify(regrouped));
      assert.deepEqual(await read(), everywhere("Desk", "News"));

      const reset = await identities.update("editor", {
        expectedSpecDigest: digestOf(regrouped),
        requestId: "presentation-cleared",
        set: { clearPresentationGroup: true },
      });
      assert.ok(reset.outcome === "done", JSON.stringify(reset));
      assert.deepEqual(await read(), everywhere("Desk"));

      const cleared = await identities.update("editor", {
        expectedSpecDigest: digestOf(reset),
        requestId: "group-cleared",
        set: { clearDisplayGroup: true },
      });
      assert.ok(cleared.outcome === "done", JSON.stringify(cleared));
      assert.deepEqual(await read(), everywhere(undefined));

      // Written as a label, the group goes as it is given: the gateway takes
      // an empty value, which the record reads as no display group.
      const raw = await identities.update("editor", {
        expectedSpecDigest: digestOf(cleared),
        requestId: "group-raw-empty",
        set: { labels: { group: "" } },
      });
      assert.ok(raw.outcome === "done", JSON.stringify(raw));
      assert.deepEqual(await read(), { ...everywhere(""), displayGroup: undefined });
    }, HOST_MAY_CHANGE_AGENTS, true);
  });

  // `listIdentities` reads the roster over the gateway's Console route. Each
  // agent, declared or created, has one record there, and the record says of
  // it what its status and its member in the mob say.
  it("the Console's listing names every agent as its status does", { skip }, async () => {
    await withGateway(
      async (identities, _rpc, mob, runtime) => {
        const outcome = await identities.create(
          [
            {
              name: "editor",
              profile: "writer",
              displayName: "Editor",
              labels: { area: "features" },
              displayGroup: "Review",
              peers: ["scout"],
            },
          ],
          { requestId: "create-editor" },
        );
        assert.ok(outcome.outcome === "done", JSON.stringify(outcome));

        // The listing is a read model of the Console. For a moment after a
        // create an answer can predate the agent, or hold its member's
        // record alone: its name for a display name, and no member id. So
        // the listing is read again, for ten seconds at most, until it
        // names both agents with their member ids and their peers.
        const listing = await eventually(
          () => runtime.listIdentities(),
          (records) =>
            records.length === 2 &&
            records.every((one) => one.memberId !== null && one.topologyPeers.length > 0),
        );
        const listed = new Map(listing.map((one) => [one.identity, one]));
        assert.deepEqual([...listed.keys()].sort(), ["editor", "scout"]);
        const members = new Map((await mob.listMembers()).map((one) => [one.agentIdentity, one]));
        for (const name of ["editor", "scout"]) {
          const record = listed.get(name);
          const member = members.get(name);
          assert.ok(record !== undefined && member !== undefined, name);
          const status = await runtime.status(name);
          assert.ok(status.sessionId !== null && status.agentRuntimeId !== null, name);
          assert.ok(typeof status.memberId === "string", name);
          // The identity to session map: the session, the member and the
          // runtime id are the ones the agent's status names.
          assert.deepEqual(
            {
              sessionId: record.sessionId,
              memberId: record.memberId,
              runtimeMemberId: record.runtimeMemberId,
              displayName: record.displayName,
            },
            {
              sessionId: status.sessionId,
              memberId: status.memberId,
              runtimeMemberId: status.agentRuntimeId,
              displayName: status.displayName,
            },
            name,
          );
          assert.deepEqual([...record.topologyPeers], [...member.wiredTo], name);
          assert.deepEqual(
            [record.addressable, record.visibility, record.health, record.runtimeKey],
            [true, "addressable", "ready", "default"],
            name,
          );
        }
        const editor = listed.get("editor");
        assert.equal(editor?.sessionId, outcome.agents[0].sessionId);
        assert.deepEqual(editor?.topologyPeers, ["scout"]);
        // The labels of the agent's record, its display group among them, and
        // under `role` its role in its mob: the name of its profile.
        assert.deepEqual(editor?.labels, { area: "features", group: "Review", role: "writer" });
        assert.equal(listed.get("scout")?.labels.role, "researcher");
      },
      HOST_MAY_CHANGE_AGENTS,
      true,
    );

    // The Console admits a signed-in caller only, unless the host opens it,
    // and this call carries no token. The gateway's refusal is the SDK's
    // typed error, with the gateway's code and kind.
    await withGateway(async (_identities, _rpc, _mob, runtime) => {
      await assert.rejects(runtime.listIdentities(), (error: unknown) => {
        assert.ok(error instanceof RpcError, String(error));
        assert.equal(error.code, -32600);
        assert.equal(error.method, "meta/console/list_identities");
        assert.deepEqual(error.data, { kind: "unauthenticated", http_status: 401 });
        return true;
      });
    });
  });

  it("archive and unarchive keep the agent", { skip }, async () => {
    await withGateway(async (identities) => {
      const digest = await created(identities);
      const early = await refusedBy(
        identities.unarchive("editor", { expectedSpecDigest: digest, requestId: "unarchive-early" }),
      );
      assert.equal(early.kind, "not_archived");

      const archived = await identities.archive("editor", {
        expectedSpecDigest: digest,
        requestId: "archive-editor",
      });
      assert.equal(archived.outcome, "done");
      assert.ok(!(await identities.list()).agents.some((agent) => agent.name === "editor"));
      const all = await identities.list({ includeArchived: true });
      assert.equal(all.agents.find((agent) => agent.name === "editor")?.archived, true);

      const restored = await identities.unarchive("editor", {
        expectedSpecDigest: digest,
        requestId: "unarchive-editor",
      });
      assert.equal(restored.outcome, "done");
      assert.equal((await identities.get("editor")).archived, false);
    });
  });

  it("remove retires the name for good", { skip }, async () => {
    await withGateway(async (identities) => {
      const digest = await created(identities);
      const removed = await identities.remove("editor", {
        expectedSpecDigest: digest,
        requestId: "remove-editor",
      });
      assert.equal(removed.outcome, "done");
      const all = await identities.list({ includeArchived: true });
      assert.ok(!all.agents.some((agent) => agent.name === "editor"));
      const reuse = await refusedBy(
        identities.create([{ name: "editor", profile: "writer" }], { requestId: "create-reuse" }),
      );
      assert.equal(reuse.kind, "name_taken");
      assert.equal(reuse.field, "agents[0].name");
      assert.equal(reuse.details.by, "removed");
    });
  });

  it("changesHold refuses every change until released", { skip }, async () => {
    await withGateway(async (identities) => {
      assert.deepEqual(await identities.changesHold(true, { reason: "deploy" }), { held: true });
      const agents = [{ name: "editor", profile: "writer" }];
      const held = await refusedBy(identities.create(agents, { requestId: "create-held" }));
      assert.equal(held.kind, "changes_held");
      assert.equal(held.retryable, true);
      assert.deepEqual(await identities.changesHold(false), { held: false });
      // The same request, unchanged, commits once the hold is released.
      const outcome = await identities.create(agents, { requestId: "create-held" });
      assert.equal(outcome.outcome, "done");
    });
  });

  it("withdraw refuses an operation no decision is held for", { skip }, async () => {
    await withGateway(async (identities) => {
      const refused = await refusedBy(identities.withdraw({ requestId: "never-asked" }));
      assert.equal(refused.kind, "decision_not_found");
    });
  });

  // A held decision is a normal answer: nothing is written, the same id and
  // request return the same state, the operation reads it by either name, and
  // its requester withdraws it. No person decides here and nothing runs.
  it("a change a person must decide is held, read and withdrawn", { skip }, async () => {
    await withGateway(async (identities) => {
      const agents = [{ name: "editor", profile: "writer" }];
      const names = async () =>
        (await identities.list({ includeArchived: true })).agents.map((agent) => agent.name);

      const held = await identities.create(agents, { requestId: "create-editor" });
      assert.ok(held.outcome === "pending_decision", JSON.stringify(held));
      assert.ok(held.operationId !== "" && held.decisionId !== "");
      assert.ok(held.deadlineMs > 0);
      assert.ok(!(await names()).includes("editor"));

      assert.deepEqual(await identities.create(agents, { requestId: "create-editor" }), held);
      assert.deepEqual(await identities.operation({ requestId: "create-editor" }), held);
      assert.deepEqual(await identities.operation({ operationId: held.operationId }), held);

      assert.deepEqual(await identities.withdraw({ requestId: "create-editor" }), {
        operationId: held.operationId,
        decisionId: held.decisionId,
      });
      // The decision is closed, and nothing was written: the operation reads
      // the withdrawal, and the same id is not asked again.
      for (const after of [
        await identities.operation({ operationId: held.operationId }),
        await identities.operation({ requestId: "create-editor" }),
      ]) {
        assert.ok(after.outcome === "refused", JSON.stringify(after));
        assert.equal(after.refusal.kind, "decision_closed");
        assert.equal(after.refusal.details.state, "withdrawn");
      }
      const again = await refusedBy(identities.withdraw({ operationId: held.operationId }));
      assert.equal(again.kind, "decision_closed");
      const asked = await refusedBy(identities.create(agents, { requestId: "create-editor" }));
      assert.equal(asked.kind, "decision_closed");
      assert.ok(!(await names()).includes("editor"));
    }, A_PERSON_DECIDES_A_CREATE);
  });

  it(
    "a create and an update set who reaches an agent and how it runs",
    { skip },
    async () => {
      await withGateway(async (identities) => {
        const made = await identities.create(
          [
            {
              name: "editor",
              profile: "writer",
              addressability: "internal_only",
              runtimeModeOverride: "turn_driven",
            },
          ],
          { requestId: "create-editor" },
        );
        assert.equal(made.outcome, "done");
        const record = await identities.get("editor");
        assert.deepEqual(
          [record.addressability, record.runtimeModeOverride],
          ["internal_only", "turn_driven"],
        );
        const listed = new Map(
          (await identities.list()).agents.map((agent) => [agent.name, agent]),
        );
        assert.deepEqual(
          [listed.get("editor")?.addressability, listed.get("editor")?.runtimeModeOverride],
          ["internal_only", "turn_driven"],
        );
        // A configured agent reads the same way, from its roster row: the
        // default addressability is left out.
        assert.deepEqual(
          [listed.get("scout")?.addressability, listed.get("scout")?.runtimeModeOverride],
          [null, "turn_driven"],
        );

        const updated = await identities.update("editor", {
          expectedSpecDigest: record.specDigest,
          requestId: "update-editor",
          set: { addressability: "addressable" },
        });
        assert.ok(updated.outcome === "done", JSON.stringify(updated));
        const after = await identities.get("editor");
        assert.deepEqual([after.addressability, after.runtimeModeOverride], [null, "turn_driven"]);
        assert.equal(after.specDigest, updated.agents[0].specDigest);
        assert.notEqual(after.specDigest, record.specDigest);

        const refused = await refusedBy(
          identities.create(
            [
              {
                name: "clerk",
                profile: "writer",
                addressability: "by_invitation" as "internal_only",
              },
            ],
            { requestId: "create-clerk" },
          ),
        );
        assert.equal(refused.kind, "invalid_request");
      });
    },
  );

  // No schedule targets the agent here, so each first answer says that none
  // was followed; a replay states nothing of them.
  it(
    "a change that stops or restores an agent says what became of its schedules",
    { skip },
    async () => {
      await withGateway(async (identities) => {
        const digest = await created(identities);
        for (const [change, effect] of [
          ["archive", "paused"],
          ["unarchive", "resumed"],
          ["remove", "ended"],
        ] as const) {
          const noneFollowed = { effect, count: 0, schedules: [], incomplete: false };
          const planned = await identities.plan(change, {
            name: "editor",
            expectedSpecDigest: digest,
            requestId: `plan-${change}-editor`,
          });
          assert.deepEqual(planned.schedules, noneFollowed, change);

          const options = { expectedSpecDigest: digest, requestId: `${change}-editor` };
          const first = await identities[change]("editor", options);
          assert.ok(first.outcome === "done", JSON.stringify(first));
          assert.deepEqual(first.agents[0].schedules, noneFollowed, change);

          const replay = await identities[change]("editor", options);
          assert.ok(replay.outcome === "done", JSON.stringify(replay));
          assert.equal(replay.operationId, first.operationId);
          assert.deepEqual(replay.agents.map((agent) => agent.name), ["editor"]);
          assert.equal(replay.agents[0].schedules, null, change);
          const read = await identities.operation({ requestId: `${change}-editor` });
          assert.ok(read.outcome === "done", JSON.stringify(read));
          assert.equal(read.agents[0].schedules, null, change);
        }

        // A change that takes no schedule with it says nothing of them.
        const record = await identities.get("scout");
        const adopted = await identities.adopt("scout", {
          expectedSpecDigest: record.specDigest,
          requestId: "adopt-scout",
        });
        assert.ok(adopted.outcome === "done", JSON.stringify(adopted));
        assert.equal(adopted.agents[0].schedules, null);
      });
    },
  );

  it(
    "the host settles the preparation of an agent it created",
    { skip },
    async () => {
      await withGateway(async (identities) => {
        const waiting = await identities.create([{ name: "editor", profile: "writer" }], {
          requestId: "create-editor",
        });
        assert.ok(waiting.outcome === "pending_preparation", JSON.stringify(waiting));
        assert.deepEqual(waiting.agents.map((agent) => agent.name), ["editor"]);
        assert.equal((await identities.get("editor")).readiness, "preparation_pending");

        const settled = await identities.settlePreparation("editor", {
          requestId: "settle-editor",
        });
        assert.ok(settled.outcome === "done", JSON.stringify(settled));
        const agent = settled.agents[0];
        assert.deepEqual([agent.name, agent.state], ["editor", "committed"]);
        assert.ok(agent.seat === "seated" || agent.seat === "owed", String(agent.seat));
        assert.notEqual((await identities.get("editor")).readiness, "preparation_pending");
        // The same id and name answer the same result and write nothing.
        const again = await identities.settlePreparation("editor", {
          requestId: "settle-editor",
        });
        assert.ok(again.outcome === "done", JSON.stringify(again));
        assert.equal(again.operationId, settled.operationId);
        // The create reads done once its agent is settled.
        assert.equal(
          (await identities.operation({ requestId: "create-editor" })).outcome,
          "done",
        );

        const settledBefore = await refusedBy(
          identities.settlePreparation("editor", { requestId: "settle-editor-2" }),
        );
        assert.equal(settledBefore.kind, "preparation_not_pending");
        const unknown = await refusedBy(
          identities.settlePreparation("nobody", { requestId: "settle-nobody" }),
        );
        assert.equal(unknown.kind, "identity_unknown");
        assert.equal(unknown.field, "name");
        // An agent the host configures, of a profile the policy does not
        // prepare, awaits none.
        const none = await refusedBy(
          identities.settlePreparation("scout", { requestId: "settle-scout" }),
        );
        assert.equal(none.kind, "preparation_not_pending");
      }, THE_HOST_PREPARES_WRITERS);
    },
  );

  it(
    "an agent that waits for its host says so and names its create",
    { skip },
    async () => {
      await withGateway(async (identities, rpc) => {
        const status = async (identity: string) =>
          parseIdentityStatus(await rpc("meta/status_identity", { identity }));
        const waiting = await identities.create([{ name: "editor", profile: "writer" }], {
          requestId: "create-editor",
        });
        assert.ok(waiting.outcome === "pending_preparation", JSON.stringify(waiting));
        // Its create is open until the host settles it.
        assert.deepEqual((await identities.get("editor")).openOperations, [waiting.operationId]);
        const listed = new Map(
          (await identities.list()).agents.map((agent) => [agent.name, agent]),
        );
        assert.deepEqual(listed.get("editor")?.openOperations, [waiting.operationId]);
        assert.deepEqual(listed.get("scout")?.openOperations, []);
        let read = await status("editor");
        assert.deepEqual([read.preparationPending, read.archived], [true, false]);

        const settled = await identities.settlePreparation("editor", {
          requestId: "settle-editor",
        });
        assert.equal(settled.outcome, "done");
        assert.deepEqual((await identities.get("editor")).openOperations, []);
        read = await status("editor");
        assert.deepEqual([read.preparationPending, read.archived], [false, false]);
      }, THE_HOST_PREPARES_WRITERS);
    },
  );

  it(
    "an archived agent says so on its status",
    { skip },
    async () => {
      await withGateway(async (identities, rpc) => {
        const status = async (identity: string) =>
          parseIdentityStatus(await rpc("meta/status_identity", { identity }));
        const digest = await created(identities);
        assert.equal((await status("editor")).archived, false);
        const archived = await identities.archive("editor", {
          expectedSpecDigest: digest,
          requestId: "archive-editor",
        });
        assert.equal(archived.outcome, "done");
        const read = await status("editor");
        assert.deepEqual([read.archived, read.preparationPending], [true, false]);
        const restored = await identities.unarchive("editor", {
          expectedSpecDigest: digest,
          requestId: "unarchive-editor",
        });
        assert.equal(restored.outcome, "done");
        assert.equal((await status("editor")).archived, false);
        assert.equal((await status("scout")).archived, false);
      });
    },
  );

  it(
    "a held change of an agent is one of its open operations",
    { skip },
    async () => {
      await withGateway(async (identities) => {
        const digest = await created(identities);
        assert.deepEqual((await identities.get("editor")).openOperations, []);

        const held = await identities.update("editor", {
          expectedSpecDigest: digest,
          requestId: "rename-editor",
          set: { displayName: "Editor II" },
        });
        assert.ok(held.outcome === "pending_decision", JSON.stringify(held));
        assert.deepEqual((await identities.get("editor")).openOperations, [held.operationId]);
        const listed = new Map(
          (await identities.list()).agents.map((agent) => [agent.name, agent]),
        );
        assert.deepEqual(listed.get("editor")?.openOperations, [held.operationId]);
        assert.deepEqual(listed.get("scout")?.openOperations, []);

        await identities.withdraw({ requestId: "rename-editor" });
        assert.deepEqual((await identities.get("editor")).openOperations, []);
        assert.equal((await identities.get("editor")).displayName, null);
      }, A_PERSON_DECIDES_A_DESCRIPTIVE_CHANGE);
    },
  );

  it(
    "a status says when the roster lists an agent served from its record",
    { skip },
    async () => {
      await withGateway(async (identities, rpc) => {
        const status = async (identity: string) =>
          parseIdentityStatus(await rpc("meta/status_identity", { identity }));
        assert.equal((await status("scout")).rosterListingSuperseded, false);
        const record = await identities.get("scout");
        const adopted = await identities.adopt("scout", {
          expectedSpecDigest: record.specDigest,
          requestId: "adopt-scout",
        });
        assert.equal(adopted.outcome, "done");
        // The roster still lists scout, and its record serves it now.
        assert.equal((await status("scout")).rosterListingSuperseded, true);
        // An agent the roster does not list says nothing.
        await created(identities);
        assert.equal((await status("editor")).rosterListingSuperseded, false);
      });
    },
  );

  it(
    "get, list, the directory and a plan say when the roster lists an agent",
    { skip },
    async () => {
      await withGateway(async (identities) => {
        const read = async (name: string) => {
          const listed = (await identities.list()).agents.find((agent) => agent.name === name);
          const peer = (await identities.directory()).peers.find((entry) => entry.name === name);
          return [
            (await identities.get(name)).rosterListingSuperseded,
            listed?.rosterListingSuperseded,
            peer?.rosterListingSuperseded,
          ];
        };
        const plannedRename = async (name: string, digest: string) =>
          (
            await identities.plan("update", {
              name,
              expectedSpecDigest: digest,
              requestId: `plan-rename-${name}`,
              set: { displayName: "Renamed" },
            })
          ).rosterListingSuperseded;

        // The roster lists scout and serves it: nothing is superseded.
        const record = await identities.get("scout");
        assert.deepEqual(await read("scout"), [false, false, false]);
        const plan = await identities.plan("adopt", {
          name: "scout",
          expectedSpecDigest: record.specDigest,
          requestId: "plan-adopt-scout",
        });
        assert.equal(plan.rosterListingSuperseded, false);

        const adopted = await identities.adopt("scout", {
          expectedSpecDigest: record.specDigest,
          requestId: "adopt-scout",
        });
        assert.equal(adopted.outcome, "done");
        // The roster still lists scout, and its record serves it now.
        assert.deepEqual(await read("scout"), [true, true, true]);
        assert.equal(await plannedRename("scout", record.specDigest), true);
        // An agent the roster does not list says nothing.
        const digest = await created(identities);
        assert.deepEqual(await read("editor"), [false, false, false]);
        assert.equal(await plannedRename("editor", digest), false);
      });
    },
  );

  // The host's configuration declares `scout` under one group. The gateway
  // stops, the configuration moves the agent to another group, and the
  // gateway starts again over the same state. The agent's record, the mob's
  // member and what a console is sent then name one group, the one the
  // configuration declares now, and the member is still on the session and
  // at the generation it had: nothing is seated again for a label. Every
  // read names that group at the first read after the start. A roster
  // refresh of the running gateway follows a further edit the same way; a
  // console's snapshot carries it from its second load, so the reads after
  // the refresh are repeated until they agree.
  it(
    "a declared agent's changed labels are read the same everywhere after a restart",
    { skip },
    async () => {
      const dir = mkdtempSync(join(tmpdir(), "meta-identities-declared-"));
      // The gateway takes this process's environment when the runtime is
      // built: it gets homes under the row's directory.
      const leaveOwnHomes = enterOwnHomes(dir);
      try {
        const before = { group: "Research", team: "Research" };
        const after = { group: "Field", team: "Field" };
        const later = { group: "Review", team: "Review" };
        const seat = async (runtime: MetaRuntime) => {
          const status = parseIdentityStatus(
            await runtime._rpc("meta/status_identity", { identity: "scout" }),
          );
          return [status.sessionId, status.generation];
        };
        const seated = await declaring(dir, { labels: before }, async (runtime) => {
          assert.deepEqual(await settled(runtime, "scout", before), everyRead(before));
          return seat(runtime);
        });
        assert.ok(seated[0] !== null, "the declared agent is bound to a session");
        const configuration = { labels: after };
        await declaring(dir, configuration, async (runtime) => {
          const first = await labelsByRead(runtime, "scout", after);
          assert.deepEqual(
            first,
            everyRead(after),
            "every read names the declared labels at the first read after the start",
          );
          assert.deepEqual(await seat(runtime), seated);
          configuration.labels = later;
          await runtime.reconcileIdentity();
          assert.deepEqual(await settled(runtime, "scout", later), everyRead(later));
          assert.deepEqual(await seat(runtime), seated);
        });
      } finally {
        leaveOwnHomes();
        rmSync(dir, { recursive: true, force: true });
      }
    },
  );

  it("directory lists what a change may name", { skip }, async () => {
    await withGateway(async (identities) => {
      const directory = await identities.directory();
      assert.deepEqual(
        directory.profiles.map((entry) => entry.profile).sort(),
        ["researcher", "writer"],
      );
      assert.ok(directory.profiles.every((entry) => entry.verdict === "allowed"));
      assert.ok(directory.peers.some((peer) => peer.name === "scout"));
      const narrowed = await identities.directory({ query: "writ" });
      assert.deepEqual(narrowed.profiles.map((entry) => entry.profile), ["writer"]);
    });
  });

  it("a model choice stays with one sibling across restart", { skip }, async () => {
    const requestId = "model-pair";
    // Reverse name order: an index in a sorted batch identifies the wrong agent.
    const agents = [
      { name: "proofreader", profile: "writer", model: "gpt-5.4-mini" },
      { name: "editor", profile: "writer" },
    ];
    const checkRecords = async (identities: IdentitiesHandle, saved: IdentityDone) => {
      const digests = new Map(saved.agents.map((agent) => [agent.name, agent.specDigest]));
      assert.equal(saved.agents.length, 2);
      assert.deepEqual([...digests.keys()].sort(), ["editor", "proofreader"]);
      const selected = await identities.get("proofreader");
      const inherited = await identities.get("editor");
      assert.equal(selected.profile, "writer");
      assert.equal(inherited.profile, "writer");
      assert.equal(selected.model, "gpt-5.4-mini");
      assert.equal(selected.modelOverride, "gpt-5.4-mini");
      assert.equal(inherited.model, "gpt-5.5");
      assert.ok(!("modelOverride" in inherited));
      assert.equal(selected.specDigest, digests.get("proofreader"));
      assert.equal(inherited.specDigest, digests.get("editor"));
    };

    await withModelGateways(async (launch) => {
      const saved = await launch(["gpt-5.4-mini"], async (identities) => {
        const { profiles } = await identities.directory();
        const writer = profiles.find((p) => p.profile === "writer");
        assert.equal(writer?.verdict, "allowed");
        assert.equal(writer.model, "gpt-5.5");
        assert.deepEqual(writer.modelChoices, ["gpt-5.4-mini"]);
        assert.deepEqual(profiles.find((p) => p.profile === "researcher")?.modelChoices, []);
        const plain = agents.map(({ name, profile }) => ({ name, profile }));
        const inherited = await identities.plan("create", { agents: plain, requestId });
        const plan = await identities.plan("create", { agents, requestId });
        assert.equal(inherited.outcome, "allow");
        assert.equal(plan.outcome, "allow");
        assert.ok(plan.rendering.includes("gpt-5.4-mini"));
        assert.notEqual(plan.requestDigest, inherited.requestDigest);
        assert.notEqual(plan.subjectDigest, inherited.subjectDigest);
        assert.equal((await identities.operation({ requestId })).outcome, "unknown");
        const made = await identities.create(agents, { requestId });
        assert.ok(made.outcome === "done");
        await checkRecords(identities, made);
        return made;
      });
      await launch(["gpt-5.4-mini"], (reopened) => checkRecords(reopened, saved));
    });
  });

  it("a withdrawn model choice refuses plan and create before either agent", { skip }, async () => {
    const requestId = "stale-model";
    await withModelGateways(async (launch) => {
      // Keep create permission, but withdraw an option a client legitimately read.
      const agents = await launch(["gpt-5.4-mini"], async (identities) => {
        const { profiles } = await identities.directory();
        const writer = profiles.find((p) => p.profile === "writer");
        assert.deepEqual(writer?.modelChoices, ["gpt-5.4-mini"]);
        const pair = [
          { name: "proofreader", profile: "writer" },
          { name: "editor", profile: "writer", model: writer.modelChoices[0] },
        ];
        assert.equal((await identities.plan("create", { agents: pair, requestId })).outcome, "allow");
        return pair;
      });
      await launch([], async (identities) => {
        const { profiles } = await identities.directory();
        const writer = profiles.find((p) => p.profile === "writer");
        assert.equal(writer?.verdict, "allowed");
        assert.deepEqual(writer.modelChoices, []);
        for (const call of [
          () => identities.plan("create", { agents, requestId }),
          () => identities.create(agents, { requestId }),
        ]) {
          const refused = await refusedBy(call());
          assert.equal(refused.code, -32058);
          assert.equal(refused.kind, "change_denied");
          assert.equal(refused.field, "agents[1].model");
          assert.equal((await identities.operation({ requestId })).outcome, "unknown");
          for (const agent of agents) {
            assert.equal((await refusedBy(identities.get(agent.name))).kind, "identity_unknown");
          }
        }

        // Neither name nor the request ID was consumed. Only the choice changes.
        const corrected = agents.map(({ name, profile }) => ({ name, profile }));
        const saved = await identities.create(corrected, { requestId });
        assert.ok(saved.outcome === "done");
        assert.deepEqual(saved.agents.map((a) => a.name).sort(), ["editor", "proofreader"]);
        for (const agent of agents) {
          const record = await identities.get(agent.name);
          assert.equal(record.model, "gpt-5.5");
          assert.ok(!("modelOverride" in record));
        }
      });
    });
  });

  it("the directory says why a profile is refused and who asks", { skip }, async () => {
    // The directory names the caller as the host's rules read it, and a
    // profile they refuse the caller says why. Under the rule that lets the
    // host on the stdio surface create, both profiles are allowed and carry
    // no cause; under a policy whose one rule is for an adoption, no rule
    // covers a create (`no_rule`); a launch without a policy says that of
    // every profile (`no_policy`). Under a rule that allows a create of one
    // named agent alone, the list answers the most generous answer an agent
    // the rules name would get: `allowed`, with no cause.
    const adoptOnly = {
      enabled: true,
      approval: {
        rules: [
          {
            change: ["adopt"],
            requester: { kind: "host", surface: "rpc" },
            outcome: { kind: "allow" },
          },
        ],
      },
    };
    const oneNamedAgent = {
      enabled: true,
      approval: {
        rules: [
          {
            change: ["create"],
            requester: { kind: "host", surface: "rpc" },
            target: { identity: ["named-one"] },
            outcome: { kind: "allow" },
          },
        ],
      },
    };
    const launches: Array<[Record<string, unknown> | null, Record<string, unknown>]> = [
      [HOST_MAY_CHANGE_AGENTS, { verdict: "allowed" }],
      [adoptOnly, { verdict: "not_allowed", cause: "no_rule" }],
      [null, { verdict: "not_allowed", cause: "no_policy" }],
      [oneNamedAgent, { verdict: "allowed" }],
    ];
    for (const [policy, told] of launches) {
      await withGateway(async (identities) => {
        const directory: Record<string, unknown> = { ...(await identities.directory()) };
        assert.deepEqual(directory.requester, { kind: "host", surface: "rpc" }, JSON.stringify(told));
        assert.deepEqual(
          [...(directory.profiles as Array<Record<string, unknown>>)].sort((a, b) =>
            String(a.profile).localeCompare(String(b.profile)),
          ),
          ["researcher", "writer"].map((profile) => ({ profile, lines: [], reason: null, model: "gpt-5.5", modelChoices: [], ...told })),
        );
      }, policy);
    }
  });

  it("plan answers the outcome and writes nothing", { skip }, async () => {
    await withGateway(async (identities) => {
      const record = await identities.get("scout");
      const plan = await identities.plan("adopt", {
        name: "scout",
        expectedSpecDigest: record.specDigest,
        requestId: "plan-adopt",
      });
      assert.equal(plan.outcome, "allow");
      assert.equal(plan.change, "adopt");
      assert.ok(plan.requestDigest.startsWith("sha256:"));
      assert.ok(plan.subjectDigest.startsWith("sha256:"));
      assert.ok(plan.rendering.includes("scout"));
      // Nothing was written: the operation is unknown, and the agent is
      // still declared by configuration.
      assert.equal((await identities.operation({ requestId: "plan-adopt" })).outcome, "unknown");
      const still = await refusedBy(
        identities.update("scout", {
          expectedSpecDigest: record.specDigest,
          requestId: "update-after-plan",
          set: { displayName: "Scout II" },
        }),
      );
      assert.equal(still.kind, "owner_read_only");
    });
  });

  it("a policy the gateway cannot read refuses the launch", { skip }, async () => {
    // The SDK sends the policy unchanged: the gateway owns its shape, and a
    // launch with a policy it cannot read fails at init, naming where.
    const allowByHost = { requester: { kind: "host", surface: "rpc" }, outcome: { kind: "allow" } };
    const cases: Array<[Record<string, unknown>, string]> = [
      // A rule names the changes it governs.
      [
        { enabled: true, approval: { rules: [allowByHost] } },
        "identity_creation.approval.rules[0].change",
      ],
      // An authority change always needs a person's decision.
      [
        {
          enabled: true,
          approval: { rules: [{ change: ["authority"], outcome: { kind: "allow" } }] },
        },
        "identity_creation.approval.rules[0]",
      ],
      // A member the policy does not have.
      [{ enabled: true, custody: "store" }, "identity_creation"],
    ];
    for (const [policy, where] of cases) {
      let failure: unknown;
      try {
        await withGateway(async () => {}, policy);
      } catch (error) {
        failure = error;
      }
      assert.ok(failure instanceof Error, JSON.stringify(policy));
      const startup = (failure as { startupError?: unknown }).startupError ?? failure;
      assert.ok(String((startup as Error).message).includes(where), String(startup));
    }
  });

  // The family's reads answer; a change, and the plan of one, is refused
  // `change_denied` and writes nothing.
  async function readsAnswerAndEveryChangeIsDenied(identities: IdentitiesHandle): Promise<void> {
    const record = await identities.get("scout");
    assert.ok(record.specDigest.startsWith("sha256:"));
    assert.ok((await identities.list()).agents.some((agent) => agent.name === "scout"));
    assert.ok(Array.isArray((await identities.directory()).profiles));
    const request = {
      name: "scout",
      expectedSpecDigest: record.specDigest,
      requestId: "adopt-scout",
    };
    for (const call of [
      () => identities.adopt("scout", request),
      () => identities.plan("adopt", request),
      () =>
        identities.create([{ name: "editor", profile: "writer" }], { requestId: "create-editor" }),
    ]) {
      const refused = await refusedBy(call());
      assert.equal(refused.kind, "change_denied");
      assert.ok(IDENTITY_REFUSAL_KINDS.has(refused.kind));
      assert.equal(refused.retryable, false);
    }
    assert.equal((await identities.operation({ requestId: "adopt-scout" })).outcome, "unknown");
    assert.deepEqual(
      (await identities.list()).agents.map((agent) => agent.name),
      ["scout"],
    );
  }

  it("a launch without the policy refuses every change", { skip }, async () => {
    // Never method not found: on a launch that gives no policy the reads
    // answer and every change is the family's refusal.
    await withGateway(readsAnswerAndEveryChangeIsDenied, null);
  });

  it("a disabled policy refuses every change", { skip }, async () => {
    await withGateway(readsAnswerAndEveryChangeIsDenied, { enabled: false });
  });

  it("a policy without a matching rule denies the change", { skip }, async () => {
    // An enabled policy governs the changes its rules name; a change no
    // rule matches gets the default, deny.
    const adoptOnly = {
      enabled: true,
      approval: {
        rules: [
          {
            change: ["adopt"],
            requester: { kind: "host", surface: "rpc" },
            outcome: { kind: "allow" },
          },
        ],
      },
    };
    await withGateway(async (identities) => {
      const record = await identities.get("scout");
      const denied = await refusedBy(
        identities.create([{ name: "editor", profile: "writer" }], { requestId: "create-editor" }),
      );
      assert.equal(denied.kind, "change_denied");
      assert.equal(denied.details.change, "create");
      const adopted = await identities.adopt("scout", {
        expectedSpecDigest: record.specDigest,
        requestId: "adopt-scout",
      });
      assert.equal(adopted.outcome, "done");
    }, adoptOnly);
  });

  it("params the gateway cannot read are the family's refusal", { skip }, async () => {
    await withGateway(async (_identities, rpc) => {
      const digest = `sha256:${"0".repeat(64)}`;
      const cases: Array<[Record<string, unknown>, string | null, string]> = [
        // A change names its operation.
        [{ name: "scout", expected_spec_digest: digest }, "request_id", "empty"],
        // A member is missing.
        [{ request_id: "r", name: "scout" }, null, "malformed"],
        // A member the request does not have.
        [
          { request_id: "r", name: "scout", expected_spec_digest: digest, custody: "store" },
          null,
          "malformed",
        ],
      ];
      for (const [params, field, problem] of cases) {
        const refused = await refusedBy(rpc("meta/identity/adopt", params));
        assert.equal(refused.kind, "invalid_request", JSON.stringify(params));
        assert.equal(refused.details.problem, problem, JSON.stringify(params));
        assert.equal(refused.field, field, JSON.stringify(params));
      }
    });
  });
});
