/**
 * The read of an agent's tools (`meta/identity/tools`) and what the SDK
 * leaves alone.
 *
 * The read sends its method with exactly the params it names and resolves a
 * typed page: the tool families, and each family's tools with what the
 * profile gives, what the agent's record adds, and whether the caller may
 * add a tool or hand it back. The reasons a tool may not be added or handed
 * back are a closed vocabulary; a token newer than this SDK is kept as its
 * token.
 *
 * The SDK sends no choice of tools: no create and no update names an agent's
 * stored tools, so an update of an agent that holds a choice leaves it.
 *
 * The plan of a change that has tools in it says what the host's rules for
 * a change of tools gave by themselves (`toolsOutcome`), beside its outcome.
 *
 * The fixture `fixtures/identity-tools-pages.json` is not recorded from a
 * running gateway. Each page is written out from the gateway's own rules
 * for one stated read, member for member: a unit as `family_unit` of
 * `identity_creation/tools_read.rs` computes it, the page as the family's
 * read in `identity_creation/gate.rs` and the surface in
 * `rpc/identity_methods.rs` complete it, and the shapes the gateway's rows
 * hold (`tests/meta_identity_methods.rs` and the rows of `tools_read.rs`).
 * The mob is the one of those rows: every profile has the comms family on
 * and no other, so its host offers no shell, no image generation and no
 * WorkGraph to an agent's enable. The pages:
 *
 * - `agent`: the stdio host reads an agent whose record adds one tool
 *   (`datetime`) and whose member was never built. The page is whole: the
 *   eight families and every tool of each.
 * - `agent_built`: the same agent after its next build, cut to the built-in
 *   family.
 * - `agent_under_a_rule`: the same agent read on a Console by a person its
 *   access rules give the agent's tools, and the one tool `task_list`; cut
 *   to four families.
 * - `agent_denied`: the same agent read on a Console by a person the access
 *   rules refuse a change of its tools; cut to two families.
 * - `agent_approval_unavailable`: the same agent read on a Console by a
 *   person with that right, where the host's rules would hold the change
 *   for a decision; cut to two families.
 * - `profile_change_denied`: the stdio host reads the profile alone where no
 *   rule of the host's identity policy names the class tools; cut to four
 *   families.
 * - `agent_owner_read_only`: the stdio host reads an agent its host
 *   configures; cut to two families.
 * - `profile_alone`: a person signed in to a Console that has no access
 *   configuration reads the profile alone; cut to two families.
 *
 * A cut page leaves whole units out, and every unit it shows is whole. The
 * Python SDK's tests read a copy of the same bytes.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import {
  ContractMismatchError,
  IDENTITY_REFUSED_CODE,
  IdentityRefusedError,
} from "../src/errors.js";
import {
  AGENT_TOOL_REASONS,
  isAgentToolReason,
  parseAgentToolsPage,
  parseIdentityChangePlan,
  toolsReadParams,
  updateAgentParams,
  type AgentSet,
  type AgentToolReason,
  type AgentToolsOptions,
  type AgentToolsPage,
  type AgentToolUnit,
} from "../src/identities.js";
import * as sdk from "../src/index.js";
import { runtimeConfig } from "./runtime-config.js";

const DIGEST = `sha256:${"a".repeat(64)}`;
const NEXT_DIGEST = `sha256:${"b".repeat(64)}`;
const OPERATION_ID = `host.${"c".repeat(32)}.req-1`;
const FIXTURE = new URL("./fixtures/identity-tools-pages.json", import.meta.url);
const PYTHON_FIXTURE = new URL(
  "../../python/tests/fixtures/identity_tools_pages.json",
  import.meta.url,
);

// The ten reasons, in the order the gateway lists them.
const CONTRACT_REASONS = [
  "tool_choices_not_taken_by_this_build",
  "access_denied",
  "no_access_configuration",
  "tool_grant_required",
  "tool_family_has_no_table",
  "tool_given_by_profile",
  "tool_not_offered_by_host",
  "tool_held_by_a_member",
  "tool_overrides_of_a_placed_agent",
  "tool_overrides_by_an_agent",
];

/**
 * The reason tokens as the gateway lists them once: the array
 * `TOOL_REASON_TOKENS` of `identity_creation/tool_overrides.rs`.
 *
 * The array is written from constants, some of other modules, so its tokens
 * are read from the row beside it, which holds the array equal to the ten
 * literal tokens, each once and in order.
 */
function gatewayToolReasons(): string[] {
  const source = readFileSync(
    new URL(
      "../../../crates/meerkat-meta/src/identity_creation/tool_overrides.rs",
      import.meta.url,
    ),
    "utf8",
  );
  const declared = [
    ...source.matchAll(/^pub const TOOL_REASON_TOKENS: \[&str; (\d+)\] = \[\n([^]*?)^\];$/gm),
  ];
  assert.equal(declared.length, 1, "TOOL_REASON_TOKENS is not declared exactly once");
  const size = Number(declared[0][1]);
  const members = declared[0][2].split("\n").filter((line) => line.trim() !== "");
  assert.equal(members.length, size, "the array's members are not one a line");
  const held = [...source.matchAll(/assert_eq!\(\s*TOOL_REASON_TOKENS,\s*\[([^]*?)\]\s*\);/g)];
  assert.equal(held.length, 1, "no single row holds TOOL_REASON_TOKENS to its literal tokens");
  const tokens = [...held[0][1].matchAll(/^\s*"([a-z_]+)",$/gm)].map((match) => match[1]);
  assert.equal(tokens.length, size, "the row does not list each token of the array");
  assert.equal(new Set(tokens).size, size, "the row lists a token twice");
  return tokens;
}

type Wire = Record<string, unknown>;
type Reply = { result: unknown } | { error: Wire };

function pages(): Record<
  | "agent"
  | "agent_built"
  | "agent_under_a_rule"
  | "agent_denied"
  | "agent_approval_unavailable"
  | "profile_change_denied"
  | "agent_owner_read_only"
  | "profile_alone",
  Wire
> {
  return JSON.parse(readFileSync(FIXTURE, "utf8"));
}

// The families, and the tools of the built-in one, in the order the gateway
// lists them.
const FAMILIES = [
  "builtins",
  "shell",
  "comms",
  "memory",
  "workgraph",
  "mob",
  "schedule",
  "image_generation",
];
const BUILTIN_TOOLS = [
  "task_list",
  "task_get",
  "task_create",
  "task_update",
  "datetime",
  "apply_patch",
  "view_image",
  "blob_save_file",
  "blob_load_file",
  "blob_inspect",
];

/** The units of a page, by the family's name. */
function unitsOf(page: AgentToolsPage): Record<string, AgentToolUnit> {
  return Object.fromEntries(page.units.map((unit) => [unit.id, unit]));
}

/**
 * A smallest page: the built-in family of a profile that does not give it,
 * with one of its tools, as the stdio host reads a profile alone. Each
 * member is replaceable (`undefined` removes it); a test that replaces one
 * says what it reads, not what a gateway sends.
 */
function pageWith(entry: Wire = {}, members: Wire = {}, unit: Wire = {}): Wire {
  const without = (raw: Wire): Wire =>
    Object.fromEntries(Object.entries(raw).filter(([, value]) => value !== undefined));
  return without({
    profile: "worker",
    can_change: true,
    access_configured: true,
    removal: "not_supported",
    units: [
      without({
        kind: "family",
        id: "builtins",
        preset: "off",
        resolved: { state: "off" },
        switchable: { enable: true, disable: false, reason: "not_removed_per_agent" },
        entries: [
          without({
            name: "datetime",
            title: "datetime",
            profile: "off",
            add: { allowed: true },
            hand_back: { allowed: true },
            ...entry,
          }),
        ],
        ...unit,
      }),
    ],
    ...members,
  });
}

async function scripted(replies: Reply[]) {
  const { MetaRuntime } = await import("../src/runtime.js");
  const rt = new MetaRuntime(runtimeConfig());
  const queue = [...replies];
  const sent: Array<{ method: string; params: unknown }> = [];
  (rt as unknown as Record<string, unknown>)._running = true;
  (rt as unknown as Record<string, unknown>)._transport = {
    sendAsync: async (request: Record<string, unknown>) => {
      await Promise.resolve();
      const method = String(request.method);
      sent.push({ method, params: request.params });
      const reply = queue.shift();
      if (reply === undefined) throw new Error(`unscripted ${method}`);
      return { jsonrpc: "2.0", id: request.id, ...reply };
    },
  };
  return { identities: rt.identities, sent };
}

async function rejection(promise: Promise<unknown>): Promise<unknown> {
  try {
    await promise;
  } catch (error) {
    return error;
  }
  throw new Error("expected a rejection");
}

/** `key` as the SDK names a wire member. */
function camel(key: string): string {
  return key.replace(/_([a-z])/g, (_, letter: string) => letter.toUpperCase());
}

describe("agent tools: request spelling", () => {
  it("the tools read names the agent, a profile or both", async () => {
    const { identities, sent } = await scripted([
      { result: pageWith() },
      { result: pageWith() },
      { result: pageWith() },
    ]);
    await identities.tools({ name: "scout" });
    await identities.tools({ profile: "researcher" });
    await identities.tools({ name: "scout", profile: "senior-researcher" });
    assert.deepEqual(sent, [
      { method: "meta/identity/tools", params: { name: "scout" } },
      { method: "meta/identity/tools", params: { profile: "researcher" } },
      {
        method: "meta/identity/tools",
        params: { name: "scout", profile: "senior-researcher" },
      },
    ]);
  });

  it("a tools read that names nothing sends nothing", async () => {
    const { identities, sent } = await scripted([]);
    for (const options of [{}, undefined]) {
      const error = await rejection(identities.tools(options as unknown as AgentToolsOptions));
      assert.ok(error instanceof TypeError);
      assert.match(error.message, /name the agent, a profile, or both/);
    }
    assert.throws(() => toolsReadParams({} as unknown as AgentToolsOptions), TypeError);
    assert.deepEqual(sent, []);
  });
});

describe("agent tools: the typed page", () => {
  const allowed = { allowed: true, reason: null };

  it("the tools of an agent are read typed", async () => {
    const { identities } = await scripted([{ result: pages().agent }]);
    const page = await identities.tools({ name: "scout" });

    assert.equal(page.profile, "worker");
    assert.equal(page.specDigest, DIGEST);
    assert.equal(page.specRevision, 2);
    assert.equal(page.sessionId, null);
    assert.equal(page.canChange, true);
    assert.equal(page.changeRefusal, null);
    assert.equal(page.accessConfigured, true);
    assert.equal(page.removal, "not_supported");
    assert.deepEqual(
      page.units.map((unit) => unit.id),
      FAMILIES,
    );
    assert.ok(page.units.every((unit) => unit.kind === "family"));
    const units = unitsOf(page);

    // The profile does not give the built-in family, and the agent's record
    // adds one of its tools: the next build mounts the family for that tool,
    // and the family's own switch stays as the profile has it.
    const builtins = units.builtins;
    assert.deepEqual(
      { ...builtins, entries: [] },
      {
        kind: "family",
        id: "builtins",
        preset: "off",
        override: "inherit",
        resolved: { state: "on", lock: null },
        // The member was never built: nothing is known of what it has
        // mounted, and what the next build mounts is not known to be usable
        // before it is built.
        active: { state: "not_known", source: "none", asOfMs: null },
        usable: { state: "not_known", reason: null },
        switchable: { enable: true, disable: false, reason: "not_removed_per_agent" },
        grants: [],
        tools: [],
        entries: [],
      },
    );
    assert.deepEqual(
      builtins.entries.map((entry) => entry.name),
      BUILTIN_TOOLS,
    );
    for (const entry of builtins.entries) {
      // A tool the record already holds is not added again, and that is
      // said without a reason; every other tool of the family can be added.
      const held = entry.name === "datetime";
      assert.deepEqual(entry, {
        name: entry.name,
        title: entry.name,
        description: null,
        profile: "off",
        stored: held ? "add" : null,
        active: null,
        usable: null,
        add: held ? { allowed: false, reason: null } : allowed,
        handBack: allowed,
      });
    }
    assert.ok(!isAgentToolReason(builtins.entries[4].add.reason));

    // A tool of a family the profile gives has nothing to add, whatever the
    // family; a tool of a family the profile does not give, and that has no
    // table of its own, is not added by itself.
    const given = { allowed: false, reason: "tool_given_by_profile" };
    const noTable = { allowed: false, reason: "tool_family_has_no_table" };
    assert.equal(units.comms.preset, "on");
    assert.equal(units.comms.entries.length, 5);
    for (const entry of units.comms.entries) assert.deepEqual(entry.add, given, entry.name);
    // The hosted tools follow the item, order and register catalogs.
    assert.deepEqual(units.workgraph.entries.slice(-6).map((entry) => entry.name), [
      "workgraph_register_revoke", "workgraph_register_spend", "workgraph_register_delete",
      "workgraph_wait", "workgraph_wait_status", "workgraph_unblock",
    ]);
    for (const family of ["shell", "memory", "workgraph", "mob", "schedule", "image_generation"]) {
      assert.equal(units[family].preset, "off", family);
      assert.ok(units[family].entries.length > 0, family);
      for (const entry of units[family].entries) assert.deepEqual(entry.add, noTable, entry.name);
    }

    for (const unit of page.units) {
      // One page has one source of what the member has mounted.
      assert.deepEqual(unit.active, { state: "not_known", source: "none", asOfMs: null }, unit.id);
      assert.deepEqual(unit.tools, [], unit.id);
      for (const entry of unit.entries) {
        // An entry says of the profile what its family's unit says, its
        // title is its tool's name, and it has no description.
        assert.equal(entry.profile, unit.preset, entry.name);
        assert.equal(entry.title, entry.name);
        assert.equal(entry.description, null, entry.name);
        // The hand-back speaks for the caller's right at this read: it is
        // allowed on every entry, also one the record holds nothing for.
        assert.deepEqual(entry.handBack, allowed, entry.name);
      }
    }
    // A tool the record adds is the one entry that says so.
    assert.deepEqual(
      page.units.flatMap((unit) => unit.entries.filter((entry) => entry.stored !== null)),
      [builtins.entries[4]],
    );
    // What the next build leaves out cannot be used then.
    assert.deepEqual(units.comms.usable, { state: "not_known", reason: null });
    assert.deepEqual(units.memory.usable, { state: "no", reason: null });

    // A family the host does not offer says so as the lock, as why it is
    // not usable and as why its enable is not taken.
    assert.deepEqual(units.shell.resolved, { state: "off", lock: "not_offered_by_host" });
    assert.deepEqual(units.shell.usable, { state: "no", reason: "not_offered_by_host" });
    assert.deepEqual(units.shell.switchable, {
      enable: false,
      disable: false,
      reason: "not_offered_by_host",
    });
    assert.deepEqual(units.comms.switchable, {
      enable: false,
      disable: false,
      reason: "always_on",
    });
    for (const [family, grant] of [
      ["workgraph", "workgraph_namespace"],
      ["mob", "spawn_profiles"],
    ]) {
      assert.deepEqual(units[family].grants, [grant], family);
      assert.deepEqual(
        units[family].switchable,
        { enable: false, disable: false, reason: "grants_authority" },
        family,
      );
    }
  });

  it("a built member says what it has mounted", async () => {
    // After the agent's next build its live member has the added tool and no
    // other tool of the family: the unit says so, and what is stored and
    // what can be added read as before.
    const { identities } = await scripted([
      { result: pages().agent_built },
      { result: pages().agent },
    ]);
    const page = await identities.tools({ name: "scout" });
    const neverBuilt = unitsOf(await identities.tools({ name: "scout" })).builtins;

    assert.deepEqual(
      page.units.map((unit) => unit.id),
      ["builtins"],
    );
    assert.equal(page.sessionId, "01994f2d-a78f-77ab-b7fa-92f32fc2a485");
    assert.deepEqual(page.units[0], {
      ...neverBuilt,
      entries: neverBuilt.entries.map((entry) => ({
        ...entry,
        active: { state: entry.name === "datetime" ? "on" : "off", source: "live", asOfMs: null },
        usable: { state: entry.name === "datetime" ? "yes" : "no", reason: null },
      })),
      active: { state: "on", source: "live", asOfMs: null },
      usable: { state: "yes", reason: null },
      tools: ["datetime"],
    });
  });

  it("a saved tool can be unavailable on the live session", () => {
    const page = parseAgentToolsPage(pageWith({
      stored: "add",
      active: { state: "off", source: "live" },
      usable: { state: "no", reason: "temporarily_unavailable" },
    }, { session_id: "01994f2d-a78f-77ab-b7fa-92f32fc2a485" }));
    const entry = page.units[0].entries[0];
    assert.equal(entry.stored, "add");
    assert.deepEqual(entry.active, { state: "off", source: "live", asOfMs: null });
    assert.deepEqual(entry.usable, { state: "no", reason: "temporarily_unavailable" });
  });

  it("a recorded build is read with its time", () => {
    // A member that is not materialized reads its last recorded build, with
    // that build's time. The unit is the memory family of a profile that
    // gives it, as the gateway's own row of a recorded build holds it.
    const page = parseAgentToolsPage({
      ...pageWith(),
      units: [
        {
          kind: "family",
          id: "memory",
          preset: "on",
          override: "inherit",
          resolved: { state: "on" },
          active: { state: "on", source: "recorded", as_of_ms: 1_700_000_000_000 },
          usable: { state: "not_known" },
          switchable: { enable: true, disable: false, reason: "not_removed_per_agent" },
          tools: ["memory_search"],
          entries: [
            {
              name: "memory_search",
              title: "memory_search",
              profile: "on",
              add: { allowed: false, reason: "tool_given_by_profile" },
              hand_back: { allowed: true },
            },
          ],
        },
      ],
    });
    const memory = page.units[0];
    assert.deepEqual(memory.active, {
      state: "on",
      source: "recorded",
      asOfMs: 1_700_000_000_000,
    });
    assert.deepEqual(memory.usable, { state: "not_known", reason: null });
    assert.deepEqual(memory.tools, ["memory_search"]);
  });

  it("a person under a rule adds single tools and no family", async () => {
    // A person the Console judges by right is offered no family's enable: a
    // unit whose enable the family offers says `access_denied`, and one
    // whose enable was refused already keeps its own reason. Of the single
    // tools the person adds the ones its rules list; any other reads
    // `tool_grant_required` on its add alone.
    const { identities } = await scripted([
      { result: pages().agent_under_a_rule },
      { result: pages().agent },
    ]);
    const page = await identities.tools({ name: "scout" });
    const ofTheHost = unitsOf(await identities.tools({ name: "scout" }));
    const units = unitsOf(page);

    assert.equal(page.canChange, true);
    assert.equal(page.changeRefusal, null);
    assert.deepEqual(Object.keys(units), ["builtins", "shell", "comms", "memory"]);
    const refused = { enable: false, disable: false, reason: "access_denied" };
    for (const [family, unit] of Object.entries(units)) {
      assert.deepEqual(
        unit.switchable,
        ofTheHost[family].switchable.enable ? refused : ofTheHost[family].switchable,
        family,
      );
    }
    assert.deepEqual(units.builtins.switchable, refused);
    assert.deepEqual(units.memory.switchable, refused);

    for (const entry of units.builtins.entries) {
      const expected =
        entry.name === "task_list"
          ? allowed
          : entry.name === "datetime"
            ? { allowed: false, reason: null }
            : { allowed: false, reason: "tool_grant_required" };
      assert.deepEqual(entry.add, expected, entry.name);
    }
    // Nothing else of the page differs from the host's read of the agent.
    for (const [family, unit] of Object.entries(units)) {
      const theirs = ofTheHost[family];
      assert.deepEqual(
        { ...unit, switchable: theirs.switchable, entries: [] },
        { ...theirs, entries: [] },
        family,
      );
      if (family !== "builtins") assert.deepEqual(unit.entries, theirs.entries, family);
      for (const entry of unit.entries) assert.deepEqual(entry.handBack, allowed, entry.name);
    }
  });

  it("no hand-back of the fixture carries a reason of the add alone", () => {
    // A hand-back is refused only where the launch or the surface refuses
    // the caller: the reasons that say why a tool is not added never sit on
    // it.
    const addOnly = [
      "tool_grant_required",
      "tool_family_has_no_table",
      "tool_given_by_profile",
      "tool_not_offered_by_host",
    ];
    for (const [name, raw] of Object.entries(pages())) {
      const page = parseAgentToolsPage(raw);
      for (const unit of page.units) {
        for (const entry of unit.entries) {
          const where = `${name}: ${entry.name}`;
          assert.ok(!addOnly.includes(entry.handBack.reason ?? ""), where);
          if (page.canChange) assert.equal(entry.handBack.allowed, true, where);
        }
      }
    }
  });

  it("every fixture page is one the gateway writes whole units of", () => {
    // What the gateway writes of every page, whoever reads it: an entry says
    // of the profile what its unit says; a unit lists at least one tool; the
    // built-in family lists its ten; one page has one source of what is
    // mounted; and a read of a profile alone states nothing of an agent.
    for (const [name, raw] of Object.entries(pages())) {
      const page = parseAgentToolsPage(raw);
      const ids = page.units.map((unit) => unit.id);
      assert.deepEqual(
        ids,
        FAMILIES.filter((family) => ids.includes(family)),
        name,
      );
      const sources = new Set(page.units.map((unit) => unit.active?.source ?? null));
      assert.equal(sources.size, 1, name);
      const ofAnAgent = page.specDigest !== null;
      for (const unit of page.units) {
        const where = `${name}: ${unit.id}`;
        assert.ok(unit.entries.length > 0, where);
        assert.equal(unit.override !== null, ofAnAgent, where);
        assert.equal(unit.active !== null, ofAnAgent, where);
        assert.equal(unit.usable !== null, ofAnAgent, where);
        assert.equal(unit.switchable.disable, false, where);
        assert.notEqual(unit.switchable.reason, null, where);
        for (const entry of unit.entries) {
          assert.equal(entry.profile, unit.preset, `${where}: ${entry.name}`);
          assert.equal(entry.title, entry.name, where);
          assert.equal(entry.description, null, `${where}: ${entry.name}`);
          assert.ok(ofAnAgent || entry.stored === null, `${where}: ${entry.name}`);
        }
      }
      const builtins = unitsOf(page).builtins;
      if (builtins !== undefined) {
        assert.deepEqual(
          builtins.entries.map((entry) => entry.name),
          BUILTIN_TOOLS,
          name,
        );
      }
    }
  });

  // An entry reads `access_denied` for every refusal of the caller as a
  // whole that has no token of its own, on both of its choices and in place
  // of any reason of its own tool; the page's `changeRefusal` is what tells
  // the cases apart, and no entry carries its kind as a reason.
  const refusals = [
    // A person the Console's access rules refuse the change.
    {
      fixture: "agent_denied",
      read: { name: "scout" },
      kind: "access_denied",
      change: null,
      stored: ["datetime"],
    },
    // A person with the right, where the host's rules would hold the change
    // for a decision, and this caller can ask for none.
    {
      fixture: "agent_approval_unavailable",
      read: { name: "scout" },
      kind: "approval_unavailable",
      change: null,
      stored: ["datetime"],
    },
    // No rule of the host's identity policy names the class tools.
    {
      fixture: "profile_change_denied",
      read: { profile: "worker" },
      kind: "change_denied",
      change: "tools",
      stored: [],
    },
    // The agent is one its host configures.
    {
      fixture: "agent_owner_read_only",
      read: { name: "host-a" },
      kind: "owner_read_only",
      change: null,
      stored: [],
    },
  ] as const;
  for (const { fixture, read, kind, change, stored } of refusals) {
    it(`the page says which refusal an entry's access_denied stands for: ${kind}`, async () => {
      const { identities, sent } = await scripted([{ result: pages()[fixture] }]);
      const page = await identities.tools(read);

      assert.deepEqual(sent, [{ method: "meta/identity/tools", params: read }]);
      assert.equal(page.canChange, false);
      assert.deepEqual(page.changeRefusal, { kind, feature: null, change });
      assert.equal(page.accessConfigured, true);
      assert.equal(page.specDigest !== null, "name" in read);
      const denied = { allowed: false, reason: "access_denied" };
      const entries = page.units.flatMap((unit) => unit.entries);
      assert.ok(entries.length > 0);
      for (const entry of entries) {
        assert.deepEqual(entry.add, denied, entry.name);
        assert.deepEqual(entry.handBack, denied, entry.name);
        assert.ok(isAgentToolReason(entry.add.reason));
      }
      assert.ok(kind === "access_denied" || !isAgentToolReason(kind));
      // What the page says of the agent is the same to every caller: a tool
      // its record adds still reads so.
      assert.deepEqual(
        entries.filter((entry) => entry.stored === "add").map((entry) => entry.name),
        stored,
      );
    });
  }

  it("the tools of a profile alone are read typed", async () => {
    const { identities } = await scripted([{ result: pages().profile_alone }]);
    const page = await identities.tools({ profile: "worker" });

    assert.equal(page.profile, "worker");
    assert.equal(page.specDigest, null);
    assert.equal(page.specRevision, null);
    assert.equal(page.canChange, false);
    assert.deepEqual(page.changeRefusal, { kind: "access_denied", feature: null, change: null });
    // Nobody can add a tool until the host lists an administrator, and every
    // entry says that in place of access_denied.
    assert.equal(page.accessConfigured, false);
    assert.equal(page.removal, "not_supported");
    const unconfigured = { allowed: false, reason: "no_access_configuration" };
    for (const unit of page.units) {
      // Nothing is stored and nothing is mounted for an agent that does not
      // exist.
      assert.equal(unit.override, null);
      assert.equal(unit.active, null);
      assert.equal(unit.usable, null);
      for (const entry of unit.entries) {
        assert.equal(entry.stored, null);
        assert.deepEqual(entry.add, unconfigured, entry.name);
        assert.deepEqual(entry.handBack, unconfigured, entry.name);
      }
    }
  });

  it("a description is read where the gateway gives one", () => {
    // No entry has a description today; the member stays optional and is
    // read when it is there, as a title that is not the tool's name is.
    const bare = parseAgentToolsPage(pageWith()).units[0].entries[0];
    assert.deepEqual([bare.title, bare.description], ["datetime", null]);
    const told = parseAgentToolsPage(
      pageWith({ title: "Date and time", description: "Reads the current date and time." }),
    ).units[0].entries[0];
    assert.deepEqual([told.name, told.title], ["datetime", "Date and time"]);
    assert.equal(told.description, "Reads the current date and time.");
  });

  it("a choice needs no reason, whether or not it is allowed", () => {
    for (const allowed of [true, false]) {
      const entry = parseAgentToolsPage(
        pageWith({ add: { allowed }, hand_back: { allowed } }),
      ).units[0].entries[0];
      assert.deepEqual(entry.add, { allowed, reason: null });
      assert.deepEqual(entry.handBack, { allowed, reason: null });
    }
  });

  it("the typed page drops no member of the fixture", () => {
    // Every member the fixture writes is a member of the object that reads
    // it, under the SDK's name for it: a member this SDK did not read would
    // show here.
    const check = (raw: unknown, value: unknown, where: string): void => {
      if (Array.isArray(raw)) {
        assert.ok(Array.isArray(value), where);
        assert.equal(raw.length, value.length, where);
        raw.forEach((item, index) => check(item, value[index], `${where}[${index}]`));
      } else if (typeof raw === "object" && raw !== null) {
        assert.ok(typeof value === "object" && value !== null, where);
        for (const [key, member] of Object.entries(raw)) {
          assert.ok(camel(key) in value, `${where}.${key} is not read`);
          check(member, (value as Wire)[camel(key)], `${where}.${key}`);
        }
      } else {
        assert.equal(value, raw, where);
      }
    };
    for (const [name, raw] of Object.entries(pages())) {
      check(raw, parseAgentToolsPage(raw), name);
    }
  });

  it("the fixture is the one the Python SDK reads", () => {
    assert.ok(readFileSync(FIXTURE).equals(readFileSync(PYTHON_FIXTURE)));
  });

  it("a page that is not the contract's is a contract mismatch", () => {
    const broken: Wire[] = [
      pageWith({}, { units: undefined }),
      pageWith({}, { profile: undefined }),
      pageWith({}, { can_change: undefined }),
      pageWith({}, { access_configured: undefined }),
      pageWith({}, { access_configured: "yes" }),
      pageWith({}, { removal: undefined }),
      pageWith({}, { change_refusal: { feature: "tool_choices_not_taken_by_this_build" } }),
      pageWith({}, {}, { resolved: undefined }),
      pageWith({}, {}, { switchable: undefined }),
      pageWith({}, {}, { switchable: { enable: false } }),
      pageWith({}, {}, { entries: undefined }),
      pageWith({ name: 7 }),
      pageWith({ title: undefined }),
      pageWith({ profile: undefined }),
      pageWith({ add: undefined }),
      pageWith({ add: { reason: "access_denied" } }),
      pageWith({ hand_back: "no" }),
      pageWith({ hand_back: { allowed: "no" } }),
    ];
    for (const raw of broken) {
      assert.throws(() => parseAgentToolsPage(raw), ContractMismatchError, JSON.stringify(raw));
    }
    assert.throws(() => parseAgentToolsPage(null), ContractMismatchError);
    assert.doesNotThrow(() => parseAgentToolsPage(pageWith()));
  });

  it("a refused tools read rejects with the family's typed error", async () => {
    const { identities } = await scripted([
      {
        error: {
          code: IDENTITY_REFUSED_CODE,
          message: "refused: identity_unknown",
          data: { kind: "identity_unknown", field: "name", retryable: false },
        },
      },
    ]);
    const error = await rejection(identities.tools({ name: "nobody" }));
    assert.ok(error instanceof IdentityRefusedError);
    assert.equal(error.kind, "identity_unknown");
    assert.equal(error.field, "name");
  });
});

describe("agent tools: the reasons are a closed vocabulary", () => {
  it("the tool reasons are the gateway's closed vocabulary", () => {
    const tokens = gatewayToolReasons();
    assert.equal(tokens.length, 10);
    assert.ok(tokens.includes("tool_held_by_a_member"));
    assert.deepEqual(
      [...AGENT_TOOL_REASONS].sort(),
      [...tokens].sort(),
      "AGENT_TOOL_REASONS and TOOL_REASON_TOKENS differ: a reason is added or " +
        "removed in both, and the change is Breaking",
    );
    // The SDK's list keeps the gateway's order, and so do the tokens this
    // file names one by one.
    assert.deepEqual([...AGENT_TOOL_REASONS], tokens);
    assert.deepEqual(CONTRACT_REASONS, tokens);
    // The union is the list's: a token outside it does not type-check as a
    // reason.
    const reason: AgentToolReason = AGENT_TOOL_REASONS[0];
    assert.ok(isAgentToolReason(reason));
    // @ts-expect-error a token outside the closed set is no AgentToolReason
    const outside: AgentToolReason = "tool_needs_a_second_approver";
    assert.ok(!isAgentToolReason(outside));
  });

  it("each reason of the vocabulary is read as known", () => {
    for (const reason of CONTRACT_REASONS) {
      const page = parseAgentToolsPage(
        pageWith({
          add: { allowed: false, reason },
          hand_back: { allowed: false, reason },
        }),
      );
      const entry = page.units[0].entries[0];
      assert.deepEqual(entry.add, { allowed: false, reason });
      assert.deepEqual(entry.handBack, { allowed: false, reason });
      assert.ok(isAgentToolReason(entry.add.reason), reason);
    }
  });

  it("a reason newer than this SDK is kept as its token", () => {
    // The page stays readable: a reason this SDK does not list never turns
    // the read into a throw. It is kept as its token, not allowed, and said
    // to be unknown. The vocabulary test is what fails.
    const page = parseAgentToolsPage(
      pageWith({
        add: { allowed: false, reason: "tool_needs_a_second_approver" },
        hand_back: { allowed: true },
        stored: "add",
      }),
    );
    const entry = page.units[0].entries[0];
    assert.deepEqual(entry.add, { allowed: false, reason: "tool_needs_a_second_approver" });
    assert.ok(!isAgentToolReason(entry.add.reason));
    assert.ok(!(AGENT_TOOL_REASONS as readonly string[]).includes(entry.add.reason ?? ""));
    // No reason is not an unknown reason's opposite: there is none to know.
    assert.equal(entry.handBack.reason, null);
    assert.ok(!isAgentToolReason(entry.handBack.reason));
  });

  it("an advisory word of the page is kept raw", () => {
    const page = parseAgentToolsPage(
      pageWith(
        { profile: "held", stored: "lend", badge: "new" },
        { removal: "by_request", notice: "kept" },
        {
          preset: "pinned",
          override: "borrow",
          resolved: { state: "pinned", lock: "host_policy" },
          active: { state: "warming", source: "replayed" },
          usable: { state: "soon", reason: "starting" },
        },
      ),
    );
    const unit = page.units[0];
    assert.equal(page.removal, "by_request");
    assert.deepEqual([unit.preset, unit.override], ["pinned", "borrow"]);
    assert.deepEqual(unit.resolved, { state: "pinned", lock: "host_policy" });
    assert.deepEqual(unit.active, { state: "warming", source: "replayed", asOfMs: null });
    assert.deepEqual(unit.usable, { state: "soon", reason: "starting" });
    assert.deepEqual([unit.entries[0].profile, unit.entries[0].stored], ["held", "lend"]);
  });

  it("the read is exported from the package", () => {
    for (const name of ["AGENT_TOOL_REASONS", "isAgentToolReason"]) {
      assert.ok(name in sdk, name);
    }
    assert.equal(typeof sdk.IdentitiesHandle.prototype.tools, "function");
  });
});

describe("agent tools: the SDK sends no choice", () => {
  // Every member an update's `set` can carry. `satisfies` fails the type
  // check when AgentSet gains a member this row does not give. The display
  // group is given as set; `clearDisplayGroup: true` beside it is refused.
  const everyMember = {
    displayName: "Scout II",
    instructions: ["Find primary sources."],
    context: { team: "research" },
    labels: { area: "archives" },
    labelsRemove: ["trial"],
    profile: "senior-researcher",
    addressability: "internal_only",
    runtimeModeOverride: "turn_driven",
    displayGroup: "Archive",
    clearDisplayGroup: false,
    presentationGroup: "Editorial",
    clearPresentationGroup: false,
  } as const satisfies Required<AgentSet>;

  it("an update of an agent that holds a choice leaves the choice", async () => {
    // An update that does not name `tool_overrides` leaves the stored choice
    // as it is, and the SDK's update cannot name it: with every member of
    // the update given, the request carries no `tool_overrides`.
    const holdsAChoice = pages().agent;
    assert.ok(JSON.stringify(holdsAChoice).includes('"stored":"add"'));
    const committed = {
      result: {
        outcome: "done",
        operation_id: OPERATION_ID,
        agents: [{ name: "scout", state: "committed" }],
      },
    };
    const { identities, sent } = await scripted([
      { result: holdsAChoice },
      committed,
      committed,
    ]);
    const page = await identities.tools({ name: "scout" });
    await identities.update("scout", {
      expectedSpecDigest: page.specDigest ?? "",
      requestId: "req-update",
      set: everyMember,
      peersAdd: ["librarian"],
      peersRemove: ["editor"],
      proposer: "host",
      sourceEvidence: {
        attestor: "host",
        subject: "scout",
        sourceRef: "ticket-1",
        observedAtMs: 5,
      },
    });
    await identities.update("scout", { expectedSpecDigest: DIGEST, requestId: "req-noop" });

    const updates = sent
      .filter((call) => call.method === "meta/identity/update")
      .map((call) => call.params as { set: Wire } & Wire);
    assert.equal(updates.length, 2);
    for (const params of updates) {
      assert.ok(!("tool_overrides" in params));
      assert.ok(!("tool_overrides" in params.set));
      assert.ok(!JSON.stringify(params).includes("tool_overrides"));
    }
    // Both groups are set. Only the legacy helper writes the group label.
    assert.deepEqual(Object.keys(updates[0].set).sort(), [
      "addressability",
      "context",
      "display_name",
      "instructions",
      "labels",
      "labels_remove",
      "presentation_group",
      "profile",
      "runtime_mode_override",
    ]);
    assert.equal(updates[0].set.presentation_group, "Editorial");
    assert.deepEqual(updates[0].set.labels, { area: "archives", group: "Archive" });
    assert.deepEqual(updates[1].set, {});
  });

  it("an update drops a tool choice its caller smuggles in", () => {
    // Nothing that sends a choice is added: a `toolOverrides` (or the wire's
    // own name) on the set or on the request is no member of an update, and
    // the request is built from the members the SDK names alone.
    const choice = { families: {}, tools: ["wait"] };
    const params = updateAgentParams({
      name: "scout",
      expectedSpecDigest: DIGEST,
      requestId: "req-update",
      set: { ...everyMember, toolOverrides: choice, tool_overrides: choice } as AgentSet,
      ...({ toolOverrides: choice, tool_overrides: choice } as object),
    });
    assert.ok(!JSON.stringify(params).includes("tool"));
  });
});

describe("agent tools: the plan of a change that has tools in it", () => {
  // The plan of a change of a class that also changes or carries an agent's
  // tools has `tools_outcome`: what the host's rules for a change of tools
  // gave by themselves, beside `outcome`, the stricter of the two, and
  // `change`, the class. A plan with no tools in it, and the plan of an
  // update of tools alone, has none. The value is advisory: one this SDK
  // does not know is kept as its text, and one that is no text is not read.
  //
  // The answers are the ones of the gateway's own rows
  // (`identity_creation/tests.rs`): a move of an agent to another profile is
  // of the class `profile`, and a move of an agent whose record holds tools
  // carries them, so the rules for a change of tools are asked too.
  const plan = {
    outcome: "allow",
    change: "profile",
    timeout_ms: 600_000,
    request_digest: DIGEST,
    subject_digest: NEXT_DIGEST,
    rendering: "update scout",
  };
  const move = {
    name: "scout",
    expectedSpecDigest: DIGEST,
    requestId: "req-1",
    set: { profile: "analyst" },
  };
  const read = {
    outcome: "allow",
    change: "profile",
    approverId: null,
    timeoutMs: 600_000,
    requestDigest: DIGEST,
    subjectDigest: NEXT_DIGEST,
    rendering: "update scout",
    schedules: null,
    rosterListingSuperseded: false,
  };

  it("a plan says what the rules for a change of tools gave", async () => {
    const notText = [true, 1, null, ["allow"], { outcome: "allow" }];
    const { identities, sent } = await scripted([
      { result: { ...plan, tools_outcome: "allow" } },
      {
        result: {
          ...plan,
          outcome: "require_approval",
          approver_id: "owner",
          tools_outcome: "require_approval",
        },
      },
      { result: plan },
      { result: { ...plan, tools_outcome: "second_approver" } },
      ...notText.map((value) => ({ result: { ...plan, tools_outcome: value } })),
    ]);

    // The agent holds tools, and both sets of rules allow the move.
    const carried = await identities.plan("update", move);
    assert.equal(carried.toolsOutcome, "allow");
    assert.deepEqual(carried, { ...read, toolsOutcome: "allow" });

    // The rules for a change of tools hold it for a person: the move is
    // held, and the class it names is still the move's.
    const held = await identities.plan("update", move);
    assert.equal(held.toolsOutcome, "require_approval");
    assert.deepEqual(held, {
      ...read,
      outcome: "require_approval",
      approverId: "owner",
      toolsOutcome: "require_approval",
    });

    // The same move of an agent that holds no tools: the member is absent,
    // and reads undefined.
    const without = await identities.plan("update", move);
    assert.equal(without.toolsOutcome, undefined);
    assert.ok(!Object.keys(without).includes("toolsOutcome"));
    assert.deepEqual(without, read);

    // An outcome newer than this SDK is kept as its text.
    assert.equal((await identities.plan("update", move)).toolsOutcome, "second_approver");

    // A value that is no text is not an outcome: it is not read.
    for (const value of notText) {
      const unread = await identities.plan("update", move);
      assert.equal(unread.toolsOutcome, undefined, JSON.stringify(value));
      assert.deepEqual(unread, read);
    }

    // Every plan above was asked with the move as it is.
    assert.deepEqual([...new Set(sent.map((request) => request.method))], ["meta/identity/plan"]);
  });

  it("plans of updates this SDK does not send are read as the gateway answers them", () => {
    // A change of a label together with a reset of the agent's tools: the
    // label's rule holds it, the rules for a change of tools allow it, and
    // the plan says both.
    const both = parseIdentityChangePlan({
      ...plan,
      outcome: "require_approval",
      change: "authority",
      approver_id: "owner",
      tools_outcome: "allow",
    });
    assert.deepEqual(both, {
      ...read,
      outcome: "require_approval",
      change: "authority",
      approverId: "owner",
      toolsOutcome: "allow",
    });

    // An update of tools alone: no class decided, `change` is the word
    // `tools`, the outcome is the tools rules' answer, and it is not said
    // twice.
    const toolsAlone = parseIdentityChangePlan({ ...plan, change: "tools" });
    assert.equal(toolsAlone.toolsOutcome, undefined);
    assert.deepEqual(toolsAlone, { ...read, change: "tools" });
  });
});
