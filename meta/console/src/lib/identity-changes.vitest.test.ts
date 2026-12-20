/**
 * Changes of long-term agents, the console's pure part: what the gateway's
 * flags offer, the requests a form writes, the outcome and the refusal in
 * words, and the request id of an action. The scripted family answers in
 * the wire's own shapes.
 */
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import { describe, expect, it } from "vitest";

import { createScriptedIdentityFamily } from "../../fixtures/scripted-identity-family.cjs";
import { accessActionLabel, isKnownAccessAction } from "./access-actions";
import { agentDisplayTitle } from "./agents";
import { parseToolOverrides } from "./agent-tools";
import { familiesFor } from "../panels/access-model";
import {
  IDENTITY_REFUSED_CODE,
  REACH_CHOICES,
  REFUSAL_KINDS_WITH_A_SENTENCE,
  RUN_MODE_CHOICES,
  UNKNOWN_REFUSAL_SENTENCE,
  refusalDetail,
  agentChangeConfirmWords,
  agentIdentityControls,
  endedRequestWords,
  labelNeedsDecisionWords,
  agentRefRequest,
  agentShownName,
  archivedAgentControls,
  consentWords,
  createAgentsRequest,
  editDraftOf,
  identityChangeFlags,
  identityRefusalOf,
  instructionOutcomeWords,
  schedulesOweRetry,
  noPickableProfileWords,
  outcomeWords,
  parseAgentPage,
  parseAgentRecord,
  parseChangePlan,
  parseIdentityDirectory,
  parseIdentityOutcome,
  planWords,
  plannedSchedulesWords,
  reachWords,
  readAllPages,
  readRefusalSentence,
  refusalFormField,
  refusalSentence,
  refusedWhenCarriedOut,
  requestIdFor,
  requesterWords,
  runModeWords,
  schedulesWords,
  seatWords,
  updateAgentRequest,
  verdictWords,
  type AgentRecord,
  type IdentityRefusal,
  type RequestIdSlot,
} from "./identity-changes";

const DIGEST = "sha256:0000000000000000000000000000000000000000000000000000000000000001";

function record(overrides: Partial<AgentRecord> = {}): AgentRecord {
  return {
    name: "keeper",
    displayName: "The keeper",
    profile: "worker",
    specDigest: DIGEST,
    specRevision: 2,
    archived: false,
    readiness: "dormant",
    openOperations: [],
    instructions: ["Keep the records.", "Answer in one paragraph."],
    context: { desk: "archive" },
    labels: { team: "records", shift: "night" },
    peers: ["helper"],
    // A record without the member: the agent has no tool choice of its own.
    toolOverrides: parseToolOverrides(undefined),
    ...overrides,
  };
}

describe("the access action words", () => {
  it("names the three permissions of agent changes in words", () => {
    expect(accessActionLabel("agent.identity.create")).toBe("Create long-term agents");
    expect(accessActionLabel("agent.identity.manage")).toBe("Edit and archive long-term agents");
    expect(accessActionLabel("agent.identity.remove")).toBe("Remove long-term agents for good");
    expect(accessActionLabel("agent.identity.*")).toBe("All long-term agent actions");
    for (const action of ["agent.identity.create", "agent.identity.manage", "agent.identity.remove"]) {
      expect(isKnownAccessAction(action)).toBe(true);
    }
    // The Access panel groups them with the other lifecycle permissions.
    expect(familiesFor(["agent.identity.create", "agent.identity.manage", "agent.identity.remove"]).map((family) => [family.id, family.actions]))
      .toEqual([["lifecycle", ["agent.identity.create", "agent.identity.manage", "agent.identity.remove"]]]);
  });
});

describe("what the gateway offers", () => {
  it("reads a flag as on only when the section says true", () => {
    expect(identityChangeFlags(undefined)).toEqual({ available: false, canCreate: false, canChange: false, canRemove: false });
    expect(identityChangeFlags({})).toEqual({ available: false, canCreate: false, canChange: false, canRemove: false });
    expect(identityChangeFlags({ identity_changes: { available: true, can_create: true, can_change: false, can_remove: true } }))
      .toEqual({ available: true, canCreate: true, canChange: false, canRemove: true });
    // A section that is not available offers nothing, whatever else it says.
    expect(identityChangeFlags({ identity_changes: { available: false, can_create: true, can_change: true, can_remove: true } }))
      .toEqual({ available: false, canCreate: false, canChange: false, canRemove: false });
    // Anything but `true` is off.
    expect(identityChangeFlags({ identity_changes: { available: true, can_create: "yes", can_change: 1 } as never }))
      .toEqual({ available: true, canCreate: false, canChange: false, canRemove: false });
  });

  it("offers an agent's controls by the section's flag and the agent's own affordance", () => {
    const all = { available: true, canCreate: true, canChange: true, canRemove: true };
    const both = { can_change_identity: true, can_remove_identity: true };
    expect(agentIdentityControls(all, both)).toEqual({ edit: true, archive: true, remove: true });
    expect(agentIdentityControls(all, { can_change_identity: false, can_remove_identity: true })).toEqual({ edit: false, archive: false, remove: true });
    expect(agentIdentityControls(all, { can_change_identity: true, can_remove_identity: false })).toEqual({ edit: true, archive: true, remove: false });
    expect(agentIdentityControls({ ...all, canChange: false }, both)).toEqual({ edit: false, archive: false, remove: true });
    expect(agentIdentityControls({ ...all, canRemove: false }, both)).toEqual({ edit: true, archive: true, remove: false });
    // An agent whose row carries no affordance (an older gateway) offers none.
    expect(agentIdentityControls(all, undefined)).toEqual({ edit: false, archive: false, remove: false });
    expect(agentIdentityControls(all, {})).toEqual({ edit: false, archive: false, remove: false });
  });

  it("offers an archived agent's controls by the section's flags", () => {
    const all = { available: true, canCreate: true, canChange: true, canRemove: true };
    expect(archivedAgentControls(all)).toEqual({ unarchive: true, remove: true });
    expect(archivedAgentControls({ ...all, canChange: false })).toEqual({ unarchive: false, remove: true });
    expect(archivedAgentControls({ ...all, canRemove: false })).toEqual({ unarchive: true, remove: false });
  });
});

describe("the requests a form writes", () => {
  it("writes a create of one agent with only what the form filled in", () => {
    expect(createAgentsRequest({ profile: "worker", name: " scout ", displayName: "", instructions: "  ", firstMessage: "", peers: [] }))
      .toEqual({ agents: [{ name: "scout", profile: "worker" }] });
    expect(createAgentsRequest({
      profile: "worker", name: "scout", displayName: "Scout", instructions: "Scout the archive.\n\nReport daily.",
      firstMessage: "Introduce yourself.", peers: ["warden", "helper"],
    })).toEqual({
      agents: [{
        name: "scout",
        profile: "worker",
        display_name: "Scout",
        // One text area is one section, as written.
        instructions: ["Scout the archive.\n\nReport daily."],
        first_message: "Introduce yourself.",
        peers: ["warden", "helper"],
      }],
    });
  });

  it("writes the new agent's tool choices into the create only where it is handed any", () => {
    const draft = { profile: "worker", name: "scout", displayName: "", instructions: "", firstMessage: "", peers: [], addressability: "addressable", runtimeMode: "" };
    expect(createAgentsRequest(draft, { families: { shell: "enable" } }))
      .toEqual({ agents: [{ name: "scout", profile: "worker", tool_overrides: { families: { shell: "enable" } } }] });
    // Handed none, the agent carries no member: not an empty one either.
    expect(createAgentsRequest(draft, undefined)).toEqual({ agents: [{ name: "scout", profile: "worker" }] });
    expect("tool_overrides" in (createAgentsRequest(draft).agents as Record<string, unknown>[])[0]).toBe(false);
  });

  it("writes an update with only what changed, at the record's spec digest", () => {
    const current = record();
    const draft = editDraftOf(current);
    expect(draft.instructions).toEqual(["Keep the records.", "Answer in one paragraph."]);
    expect(updateAgentRequest(current, draft)).toEqual({
      request: { name: "keeper", expected_spec_digest: DIGEST, set: {} },
      changed: false,
    });
    const built = updateAgentRequest(current, {
      displayName: "Keeper of records",
      instructions: ["Keep them in order.", "   "],
      context: '{"desk": "vault"}',
      labels: [{ key: "team", value: "vault" }, { key: "floor", value: "2" }],
      profile: "reviewer",
      peers: ["warden"],
    });
    expect(built).toEqual({
      request: {
        name: "keeper",
        expected_spec_digest: DIGEST,
        set: {
          display_name: "Keeper of records",
          // A section left empty is dropped.
          instructions: ["Keep them in order."],
          context: { desk: "vault" },
          labels: { team: "vault", floor: "2" },
          labels_remove: ["shift"],
          profile: "reviewer",
        },
        peers_add: ["warden"],
        peers_remove: ["helper"],
      },
      changed: true,
    });
  });

  it("sends a context only when it is another JSON value, and says when it is none", () => {
    const current = record();
    // The same value written another way is no change.
    const same = updateAgentRequest(current, { ...editDraftOf(current), context: '{ "desk":"archive" }' });
    expect("request" in same && same.changed).toBe(false);
    expect(updateAgentRequest(current, { ...editDraftOf(current), context: "{desk}" })).toEqual({ contextError: "The context is not valid JSON." });
    // A context cannot be taken away: an update's absent context is unchanged.
    expect(updateAgentRequest(current, { ...editDraftOf(current), context: "" }))
      .toEqual({ contextError: "A context can be replaced, not removed." });
    const none = record({ context: undefined });
    const untouched = updateAgentRequest(none, editDraftOf(none));
    expect("request" in untouched && untouched.changed).toBe(false);
  });

  it("sends a display name the form emptied, so the gateway says what is wrong with it", () => {
    const current = record();
    const built = updateAgentRequest(current, { ...editDraftOf(current), displayName: " " });
    expect("request" in built && built.request.set).toEqual({ display_name: "" });
  });

  it("opens Edit with an empty display name for an agent that has none", () => {
    // The record of an agent without a display name carries no such member:
    // the form opens empty and, left alone, sends none.
    const unnamed = record({ name: "night-desk", displayName: undefined });
    const draft = editDraftOf(unnamed);
    expect(draft.displayName).toBe("");
    const untouched = updateAgentRequest(unnamed, draft);
    expect("request" in untouched && untouched.changed).toBe(false);
    const named = updateAgentRequest(unnamed, { ...draft, displayName: "Night desk" });
    expect("request" in named && named.request.set).toEqual({ display_name: "Night desk" });
    // A display name is a display name, whatever it says: one that reads
    // like the agent's name opens as it is.
    expect(editDraftOf(record({ name: "night-desk", displayName: "night-desk" })).displayName).toBe("night-desk");
  });

  it("names the agent and the digest its record reads for a change of the whole agent", () => {
    expect(agentRefRequest(record())).toEqual({ name: "keeper", expected_spec_digest: DIGEST });
  });
});

describe("the request id of an action", () => {
  it("keeps the id for the same request and takes a new one for a changed request", () => {
    let minted = 0;
    const mint = () => `id-${(minted += 1)}`;
    const first = requestIdFor(null, "create", { agents: [{ name: "scout", profile: "worker" }] }, mint);
    expect(first.requestId).toBe("id-1");
    // The same request again, its members in another order: the same id.
    const again = requestIdFor(first, "create", { agents: [{ profile: "worker", name: "scout" }] }, mint);
    expect(again).toBe(first);
    expect(minted).toBe(1);
    // A changed request is another request.
    const changed = requestIdFor(again, "create", { agents: [{ name: "ranger", profile: "worker" }] }, mint);
    expect(changed.requestId).toBe("id-2");
    // The same body as another change is another request too.
    const slot: RequestIdSlot = requestIdFor(null, "archive", { name: "scout", expected_spec_digest: DIGEST }, mint);
    expect(requestIdFor(slot, "remove", { name: "scout", expected_spec_digest: DIGEST }, mint).requestId).not.toBe(slot.requestId);
  });
});

describe("reading the family's answers", () => {
  it("reads the outcomes the scripted family answers, and its refusal as the one error", () => {
    const family = createScriptedIdentityFamily({ now: () => 1_000 });
    const created = family.handle("meta/identity/create", {
      request_id: "r-1",
      agents: [{ name: "scout", profile: "worker", first_message: "owed: hello" }],
    });
    const outcome = parseIdentityOutcome(created.result);
    expect(outcome).toMatchObject({ outcome: "done", agents: [{ name: "scout", state: "committed", specRevision: 1, seat: "owed" }] });
    expect(outcome && "operationId" in outcome ? outcome.operationId : "").toMatch(/^human\.[0-9a-f]{32}\.r-1$/);

    const held = parseIdentityOutcome(family.handle("meta/identity/create", {
      request_id: "r-2",
      agents: [{ name: "auditor", profile: "reviewer" }],
    }).result);
    // The decision of a new agent is open a day, as a gateway's is where the host's rules name no time of their own.
    expect(held).toMatchObject({ outcome: "pending_decision", decisionId: "decision-1", deadlineMs: 86_401_000 });

    const preparing = parseIdentityOutcome(family.handle("meta/identity/create", {
      request_id: "r-3",
      agents: [{ name: "porter", profile: "worker", labels: { preparation: "host" } }],
    }).result);
    expect(preparing).toMatchObject({ outcome: "pending_preparation", agents: [{ name: "porter", state: "pending_preparation" }] });

    const refused = family.handle("meta/identity/create", { request_id: "r-4", agents: [{ name: "scout", profile: "worker" }] });
    expect(refused.error.code).toBe(IDENTITY_REFUSED_CODE);
    const refusal = identityRefusalOf({ rpcError: refused.error });
    expect(refusal).toMatchObject({ kind: "name_taken", field: "agents[0].name", retryable: false });
    expect(refusal?.detail).toBe(refused.error.message);
    expect(refusal?.data.by).toBe("identity");
    // Another JSON-RPC error is no refusal of the family.
    expect(identityRefusalOf({ rpcError: { code: -32602, message: "no", data: { kind: "invalid" } } })).toBeNull();
    expect(identityRefusalOf(new Error("timeout"))).toBeNull();

    expect(parseIdentityOutcome(family.handle("meta/identity/operation", { request_id: "never" }).result))
      .toMatchObject({ outcome: "unknown" });
    expect(parseIdentityOutcome({ outcome: "refused", kind: "owner_read_only", field: "name", retryable: false, detail: "Change it in configuration." }))
      .toMatchObject({ outcome: "refused", refusal: { kind: "owner_read_only", field: "name", detail: "Change it in configuration." } });
    expect(parseIdentityOutcome({ outcome: "notify" })).toBeNull();
    expect(parseIdentityOutcome({ outcome: "pending_decision", operation_id: "x" })).toBeNull();
  });

  it("reads a record and a page as the family writes them, and keeps no word of how an agent entered", () => {
    const family = createScriptedIdentityFamily();
    const read = parseAgentRecord(family.handle("meta/identity/get", { name: "warden" }).result);
    expect(read).toMatchObject({
      name: "warden",
      displayName: "The warden",
      profile: "worker",
      specRevision: 1,
      archived: false,
      readiness: "dormant",
      instructions: ["Guard the records.", "Answer in one paragraph."],
      labels: { team: "records" },
      peers: ["helper"],
      provenance: { requesterKind: "agent", requester: "helper", atMs: 1_762_000_000_000, consentForm: "allowed" },
    });
    expect(read?.specDigest).toMatch(/^sha256:[0-9a-f]{64}$/);
    expect(JSON.stringify(read)).not.toMatch(/entered|created/);
    // An agent whose record says nothing of who asked reads without it.
    expect(parseAgentRecord(family.handle("meta/identity/get", { name: "helper" }).result)?.provenance).toBeUndefined();
    expect(parseAgentRecord({ name: "x" })).toBeNull();

    family.seed({ name: "oldhand", display_name: "Old hand", archived: true });
    const page = parseAgentPage(family.handle("meta/identity/list", { include_archived: true }).result);
    // The page's order is the gateway's own (here: the order the agents came
    // to exist in), not name order; the console keeps it.
    expect(page.agents.map((agent) => [agent.name, agent.archived])).toEqual([["helper", false], ["warden", false], ["oldhand", true]]);
    expect(page.next).toBeUndefined();
  });

  it("reads from a record and a page that the host's configuration also lists the agent, only where it says true", () => {
    // The gateway writes `roster_listing_superseded` on a record and on a
    // page's agent only when it is true: the host's configuration lists the
    // name while the agent is served from its own record.
    const family = createScriptedIdentityFamily();
    family.seed({ name: "keeper", display_name: "The keeper", roster_listing_superseded: true });
    const keeper = family.handle("meta/identity/get", { name: "keeper" }).result;
    expect(keeper.roster_listing_superseded).toBe(true);
    expect(parseAgentRecord(keeper)?.rosterListingSuperseded).toBe(true);
    const page = parseAgentPage(family.handle("meta/identity/list", {}).result);
    expect(page.agents.map((agent) => [agent.name, agent.rosterListingSuperseded === true]))
      .toEqual([["helper", false], ["warden", false], ["keeper", true]]);
    // A record that does not say so, or says it another way than `true`,
    // reads without it.
    const warden = family.handle("meta/identity/get", { name: "warden" }).result;
    expect("roster_listing_superseded" in warden).toBe(false);
    for (const said of [undefined, false, "true", 1, null]) {
      const read = parseAgentRecord(said === undefined ? warden : { ...warden, roster_listing_superseded: said });
      expect(read !== null && !("rosterListingSuperseded" in read)).toBe(true);
    }
  });

  it("keeps only model IDs listed on that profile, never inferring choices from defaults or peers", () => {
    const page = parseIdentityDirectory({
      model_choices: ["team/outside"],
      profiles: [
        { profile: "worker", verdict: "allowed", model: "team/base", model_choices: ["team/fast", "team/fast", null, "", " ", { id: "team/other" }, "team/deep"] },
        { profile: "legacy", verdict: "allowed", model: "team/default", model_choices: "team/other" },
        { profile: "blank", verdict: "allowed", model: {}, model_choices: [] },
      ],
      peers: [{ name: "helper", profile: "legacy", model_choices: ["team/fast"] }],
    });
    expect(page.profiles[0]).toMatchObject({ model: "team/base", modelChoices: ["team/fast", "team/deep"] });
    expect(page.profiles[1]).toStrictEqual({ profile: "legacy", verdict: "allowed", lines: [], model: "team/default" });
    expect(page.profiles[2]).toStrictEqual({ profile: "blank", verdict: "allowed", lines: [] });
    expect(page.peers[0]).not.toHaveProperty("modelChoices");
    expect(refusalFormField("create", "agents[0].model")).toBe("model");
    expect(refusalFormField("update", "set.model")).toBe("model");
    expect(refusalFormField("update", "set.clear_model")).toBe("model");
  });

  it("only offers edits from the member’s own model choices, preserving a reset-only offer", () => {
    const source = createScriptedIdentityFamily().handle("meta/identity/get", { name: "warden" }).result;
    const saved = { ...source, model: "fast", model_override: "fast", profile_model: "base" };
    const read = parseAgentRecord({ ...saved, model_choices: ["fast", "deep", "fast"] })!;
    expect(read).toMatchObject({ modelChoices: ["fast", "deep"], profileModel: "base", modelOverride: "fast" });
    const draft = editDraftOf(read);
    expect(draft.model).toBe("fast");
    expect(updateAgentRequest(read, draft)).toMatchObject({ changed: false });
    expect(updateAgentRequest(read, { ...draft, model: "deep" })).toEqual({
      request: { name: read.name, expected_spec_digest: read.specDigest, set: { model: "deep" } },
      changed: true,
    });
    const resetOnly = parseAgentRecord({ ...saved, model_choices: [] })!;
    expect(updateAgentRequest(resetOnly, { ...draft, model: "" })).toEqual({
      request: { name: read.name, expected_spec_digest: read.specDigest, set: { clear_model: true } },
      changed: true,
    });
    expect(updateAgentRequest(resetOnly, { ...draft, model: "deep" })).toHaveProperty("modelError");
    expect(updateAgentRequest(read, { ...draft, model: "deep", profile: "other" })).toHaveProperty("modelError");
    for (const choices of [undefined, null, "fast", [" fast"], ["fast", false]]) {
      const legacy = parseAgentRecord({ ...saved, model_choices: choices })!;
      expect(legacy.modelChoices).toBeUndefined();
      expect(editDraftOf(legacy).model).toBeUndefined();
      expect(updateAgentRequest(legacy, { ...draft, model: "" })).toHaveProperty("modelError");
    }
  });

  it("preserves untouched blank charter sections during a model-only update", () => {
    const current = record({ displayName: " Keeper ", instructions: ["A", "", "  ", "B"], modelChoices: ["new"] });
    const draft = { ...editDraftOf(current), model: "new" };
    expect(updateAgentRequest(current, draft)).toEqual({
      request: { name: current.name, expected_spec_digest: DIGEST, set: { model: "new" } },
      changed: true,
    });
    expect(updateAgentRequest(current, { ...draft, instructions: ["", "", "  ", "B"] }))
      .toMatchObject({ request: { set: { model: "new", instructions: ["", "  ", "B"] } } });
  });

  it("distinguishes a release still owed from a missing or malformed observation", () => {
    const source = createScriptedIdentityFamily().handle("meta/identity/get", { name: "warden" }).result;
    for (const value of [true, false, null, "false", 1, undefined]) {
      expect(parseAgentRecord({ ...source, build_release_owed: value })?.buildReleaseOwed)
        .toBe(typeof value === "boolean" ? value : undefined);
    }
  });

  it("does not clear an unlisted saved override when editing the charter", () => {
    const current = record({ modelOverride: "retired", modelChoices: ["new"] });
    const draft = { ...editDraftOf(current), instructions: ["Inspect the report."] };
    expect(updateAgentRequest(current, draft)).toEqual({
      request: { name: current.name, expected_spec_digest: DIGEST, set: { instructions: draft.instructions } },
      changed: true,
    });
  });

  it("reads the directory's flat verdict and says each in words", () => {
    const directory = parseIdentityDirectory(createScriptedIdentityFamily().handle("meta/identity/directory", {}).result);
    expect(directory.profiles).toEqual([
      { profile: "worker", verdict: "allowed", lines: [] },
      { profile: "reviewer", verdict: "needs_decision", lines: ["A person decides each new reviewer."] },
      { profile: "operator", verdict: "not_allowed", lines: [], cause: "rule_denies" },
    ]);
    expect(directory.peers.map((peer) => [peer.name, peer.displayName, peer.verdict])).toEqual([["helper", "Helper", "allowed"], ["warden", "The warden", "allowed"]]);
    // A profile that is not allowed has no line under its verdict: a gateway
    // gives a profile's entry no reason, and why is said once, over the list.
    expect(directory.profiles.map((profile) => verdictWords(profile))).toEqual([
      { label: "Allowed", tone: "ok", detail: [], pickable: true },
      { label: "Needs approval", tone: "warn", detail: ["A person decides each new reviewer."], pickable: true },
      { label: "Not allowed", tone: "neutral", detail: [], pickable: false },
    ]);
    // A peer that is not allowed keeps the reason its rule gives.
    expect(verdictWords({ verdict: "not_allowed", lines: [], reason: "The host's rules keep the helper to its own desk." }))
      .toEqual({ label: "Not allowed", tone: "neutral", detail: ["The host's rules keep the helper to its own desk."], pickable: false });
    // A verdict this console does not know is shown as it is and stays pickable.
    expect(verdictWords({ verdict: "probation", lines: [] })).toMatchObject({ label: "probation", pickable: true });
    // The verdict is a member of the entry itself: a nested one is none.
    expect(parseIdentityDirectory({ profiles: [{ profile: "worker", verdict: { verdict: "allowed" } }], peers: [] }).profiles[0].verdict).toBe("");
  });

  it("reads why a profile is refused and who asks, and keeps what it does not know", () => {
    // The scripted family says who the caller is for the host's rules: a
    // signed-in person by the kind alone, a Console that signs nobody in as
    // the host on its surface.
    expect(parseIdentityDirectory(createScriptedIdentityFamily().handle("meta/identity/directory", {}).result).requester)
      .toEqual({ kind: "human" });
    expect(parseIdentityDirectory(
      createScriptedIdentityFamily({ requester: { kind: "host", id: "console" } }).handle("meta/identity/directory", {}).result,
    ).requester).toEqual({ kind: "host", surface: "console" });

    const page = parseIdentityDirectory({
      requester: { kind: "service", surface: "batch", tenant: "north" },
      profiles: [
        { profile: "worker", verdict: "not_allowed", cause: "no_rule" },
        { profile: "reviewer", verdict: "not_allowed", cause: "quota_reached" },
        { profile: "operator", verdict: "allowed" },
      ],
      peers: [{ name: "helper", profile: "worker", verdict: "not_allowed", cause: "no_rule" }],
    });
    // Both are advisory: a kind and a cause this console does not know are
    // kept as the gateway sent them.
    expect(page.requester).toEqual({ kind: "service", surface: "batch" });
    expect(page.profiles).toEqual([
      { profile: "worker", verdict: "not_allowed", lines: [], cause: "no_rule" },
      { profile: "reviewer", verdict: "not_allowed", lines: [], cause: "quota_reached" },
      { profile: "operator", verdict: "allowed", lines: [] },
    ]);
    // A cause is a profile's: a peer's entry carries none.
    expect("cause" in page.peers[0]).toBe(false);

    // A gateway that says neither: the page carries neither.
    const older = parseIdentityDirectory({ profiles: [{ profile: "worker", verdict: "not_allowed" }], peers: [] });
    expect("requester" in older).toBe(false);
    expect("cause" in older.profiles[0]).toBe(false);
    // A requester that names no kind is none.
    for (const requester of ["host", { surface: "console" }, { kind: 7 }, null]) {
      expect("requester" in parseIdentityDirectory({ requester, profiles: [], peers: [] }), JSON.stringify(requester)).toBe(false);
    }
  });

  it("says over the profiles why none of them can be picked, and what in the host's configuration changes it", () => {
    const refused = (...causes: Array<string | undefined>) => causes.map((cause, index) => ({
      profile: `profile-${index}`,
      verdict: "not_allowed",
      lines: [],
      ...(cause ? { cause } : {}),
    }));
    const TITLE = "None of these profiles can be picked.";
    const consoleHost = { kind: "host", surface: "console" };
    const person = { kind: "human" };

    // A rule may already cover the caller for a particular name. Report
    // the default denial and the known requester, not a rule to add.
    const denial = "For an unlisted name without authority labels, the host denies the request by default.";
    const guidance = "Check how the host's identity policy (\"identity_creation\") covers this caller and these profiles.";
    for (const [requester, reported] of [
      [consoleHost, '{"kind": "host", "surface": "console"}'],
      [person, '{"kind": "human"}'],
      [{ kind: "agent" }, '{"kind": "agent"}'],
      [{ kind: "host" }, '{"kind": "host"}'],
      [{ kind: "host", surface: "rpc" }, '{"kind": "host", "surface": "rpc"}'],
    ] as const) {
      expect(noPickableProfileWords({ profiles: refused("no_rule", "no_rule"), requester })).toEqual({
        title: TITLE,
        lines: [denial, `${guidance} Reported requester: ${reported}.`],
      });
    }
    // Do not guess an absent or unknown requester.
    for (const requester of [undefined, { kind: "service", surface: "batch" }]) {
      expect(noPickableProfileWords({ profiles: refused("no_rule"), ...(requester ? { requester } : {}) })).toEqual({
        title: TITLE,
        lines: [denial, guidance],
      });
    }

    // A rule denies.
    expect(noPickableProfileWords({ profiles: refused("rule_denies", "rule_denies"), requester: person })).toEqual({
      title: TITLE,
      lines: [
        "A rule of the host denies a new agent of each of these profiles when a signed-in person asks for one.",
        "To allow it, that rule is changed in the host's identity policy (\"identity_creation\").",
      ],
    });
    // The rules ask for a decision that nobody can give.
    expect(noPickableProfileWords({ profiles: refused("approval_unavailable"), requester: consoleHost })).toEqual({
      title: TITLE,
      lines: [
        "The host needs an approver when this console asks for a new agent of these profiles, but cannot identify one.",
        "Check the approver specified by the rule or default in the host's identity policy (\"identity_creation\").",
      ],
    });
    // The launch has no policy: who asks changes nothing.
    expect(noPickableProfileWords({ profiles: refused("no_policy", "no_policy"), requester: consoleHost })).toEqual({
      title: TITLE,
      lines: [
        "This team runs without an enabled identity policy, so no agent is created or changed while it runs.",
        "To allow it, the team is started with an identity policy (\"identity_creation\") that is enabled.",
      ],
    });
    // Causes that differ, a cause this console does not know, and a gateway
    // that gives none: what is common to them is said, and no more.
    for (const profiles of [refused("no_rule", "rule_denies"), refused("quota_reached"), refused(undefined, undefined)]) {
      expect(noPickableProfileWords({ profiles, requester: person })).toEqual({
        title: TITLE,
        lines: [
          "The host's rules do not allow a new agent of any of these profiles when a signed-in person asks for one.",
          "That is changed in the host's identity policy (\"identity_creation\").",
        ],
      });
    }

    // A list with a profile that can be picked says nothing over it, and so
    // does a team that lists no profile: that has a hint of its own.
    expect(noPickableProfileWords({
      profiles: [...refused("no_rule"), { profile: "worker", verdict: "allowed", lines: [] }],
      requester: person,
    })).toBeNull();
    expect(noPickableProfileWords({
      profiles: [...refused("no_rule"), { profile: "reviewer", verdict: "needs_decision", lines: [] }],
      requester: person,
    })).toBeNull();
    // A verdict this console does not know can be picked.
    expect(noPickableProfileWords({ profiles: [...refused("no_rule"), { profile: "trial", verdict: "probation", lines: [] }] })).toBeNull();
    expect(noPickableProfileWords({ profiles: [], requester: person })).toBeNull();
  });

  it("reads a plan as the family writes it and says its outcome in words", () => {
    const family = createScriptedIdentityFamily();
    const digest = family.handle("meta/identity/get", { name: "warden" }).result.spec_digest;
    const ask = (profile: string) => family.handle("meta/identity/plan", {
      change: "update", request_id: `plan-${profile}`, name: "warden", expected_spec_digest: digest, set: { profile },
    });
    expect(parseChangePlan(ask("operator").result)).toEqual({ outcome: "allow" });
    family.setProfileChange("reviewer", "require_approval");
    expect(parseChangePlan(ask("reviewer").result)).toEqual({ outcome: "require_approval" });
    expect(parseChangePlan({ change: "profile" })).toBeNull();
    expect(parseChangePlan(null)).toBeNull();
    expect(planWords({ outcome: "allow" })).toEqual({ tone: "ok", label: "Allowed", line: "The host's rules allow this change." });
    // A change its host is only told about is made like an allowed one.
    expect(planWords({ outcome: "notify" })).toEqual(planWords({ outcome: "allow" }));
    expect(planWords({ outcome: "require_approval" }))
      .toEqual({ tone: "warn", label: "Needs approval", line: "A person must approve this change before it is made." });
    // An outcome this console does not know says nothing: no raw token.
    expect(planWords({ outcome: "probation" })).toBeNull();
    // A plan writes nothing and holds nothing.
    expect(family.agents.get("warden").profile).toBe("worker");
    expect(family.decisionStatuses()).toEqual([]);
  });

  it("reads every page of a paged read and stops on a cursor it was already given", async () => {
    const family = createScriptedIdentityFamily({ pageSize: 1 });
    family.seed({ name: "oldhand", archived: true });
    const names = await readAllPages(async (after) => {
      const page = parseAgentPage(family.handle("meta/identity/list", { include_archived: true, ...(after ? { after } : {}) }).result);
      return { items: page.agents.map((agent) => agent.name), next: page.next };
    });
    // Each page is read after the name the page before named, in the
    // gateway's order: nothing is sorted and nothing is skipped.
    expect(names).toEqual(["helper", "warden", "oldhand"]);
    let reads = 0;
    const looped = await readAllPages(async () => {
      reads += 1;
      return { items: [reads], next: "same" };
    });
    expect(looped).toEqual([1, 2]);
  });
});

describe("where a refusal belongs", () => {
  it("maps a path into the create and the update the form wrote onto its field", () => {
    expect(refusalFormField("create", "agents[0].name")).toBe("name");
    expect(refusalFormField("create", "agents[0].profile")).toBe("profile");
    expect(refusalFormField("create", "agents[0].display_name")).toBe("display_name");
    expect(refusalFormField("create", "agents[0].instructions")).toBe("instructions");
    expect(refusalFormField("create", "agents[0].instructions[1]")).toBe("instructions");
    expect(refusalFormField("create", "agents[0].first_message")).toBe("first_message");
    expect(refusalFormField("create", "agents[0].peers[1]")).toBe("peers");
    // The console's create names one agent: another agent's field is none of the form's.
    expect(refusalFormField("create", "agents[1].name")).toBeNull();
    expect(refusalFormField("create", "request_id")).toBeNull();
    expect(refusalFormField("create", undefined)).toBeNull();
    expect(refusalFormField("update", "set.display_name")).toBe("display_name");
    expect(refusalFormField("update", "set.instructions")).toBe("instructions");
    expect(refusalFormField("update", "set.context")).toBe("context");
    expect(refusalFormField("update", "set.labels")).toBe("labels");
    expect(refusalFormField("update", "set.labels_remove")).toBe("labels");
    expect(refusalFormField("update", "set.profile")).toBe("profile");
    expect(refusalFormField("update", "peers_add[0]")).toBe("peers");
    expect(refusalFormField("update", "peers_remove[2]")).toBe("peers");
    // The agent, its digest and the request id are no field of the form.
    expect(refusalFormField("update", "name")).toBeNull();
    expect(refusalFormField("update", "expected_spec_digest")).toBeNull();
    expect(refusalFormField("archive", "name")).toBeNull();
    expect(refusalFormField("update", "agents[0].name")).toBeNull();
  });

  it("says each refusal in the console's own sentence, and keeps the gateway's for the details", () => {
    // The gateway's vocabulary of refusal kinds is closed: the console has
    // a sentence of its own for every kind of it. The list may close with
    // a second block (`also`) for a kind that is said in another kind's
    // token: its tokens are read too.
    const source = readFileSync(resolve(__dirname, "../../../crates/meerkat-meta/src/identity_creation/refusal.rs"), "utf8");
    const vocabulary = /closed_tokens!\(IdentityRefusalKind \{([^}]*)\}(?: also \{([^}]*)\})?\);/.exec(source);
    const kinds = Array.from(`${vocabulary?.[1] ?? ""}${vocabulary?.[2] ?? ""}`.matchAll(/=> "([a-z_]+)"/g)).map((match) => match[1]!);
    expect(kinds.length).toBeGreaterThan(50);
    expect(kinds.filter((kind) => !REFUSAL_KINDS_WITH_A_SENTENCE.includes(kind))).toEqual([]);
    // Beside them only the gateway's other answers and the console's own.
    expect(REFUSAL_KINDS_WITH_A_SENTENCE.filter((kind) => !kinds.includes(kind)).sort())
      .toEqual(["access_denied", "caller_unknown", "no_decision_store", "not_offered", "read_only"]);
    const refusal = (kind: string, detail = "") => ({ kind, retryable: false, detail, data: {} });
    for (const kind of REFUSAL_KINDS_WITH_A_SENTENCE) {
      const sentence = refusalSentence(refusal(kind, "The gateway's own words about the mob and its request_id."));
      // A sentence of the console: a person's words, never the gateway's,
      // never the kind, and nothing a person cannot act on.
      expect(sentence).toMatch(/^[A-Z].*\.$/);
      expect(sentence).not.toBe(UNKNOWN_REFUSAL_SENTENCE);
      expect(sentence).not.toContain(kind);
      expect(sentence).not.toMatch(/\bmobs?\b|request.?id|operation.?id|digest|\badopt|sha256|\bspec\b|\bgateway\b|_/i);
    }
    expect(refusalSentence(refusal("name_taken", "The name is taken: choose another.")))
      .toBe("This name is taken. Choose another; a removed agent's name is never free again.");
    expect(refusalSentence(refusal("stale_spec"))).toBe("This agent changed since you opened it. Read it again, then make your change.");
    expect(refusalSentence(refusal("owner_read_only"))).toBe("This agent is set up in the host's configuration and cannot be changed here. Change it in the configuration.");
    // An archive or a removal of an agent that still has teams it created: what to do
    // first, in the console's words; the gateway's sentence is the detail.
    expect(refusalSentence(refusal("owns_mobs", "The agent still owns mobs it created.")))
      .toBe("This agent still has teams it created, and archiving or removing it would remove them. Have the agent end its teams first, or keep the agent.");
    expect(refusalDetail(refusal("owns_mobs", "The agent still owns mobs it created."))).toBe("The agent still owns mobs it created.");
    // A kind the console does not know, or none: the plain sentence.
    expect(refusalSentence(refusal("quota_exceeded", "A sentence of a later gateway."))).toBe(UNKNOWN_REFUSAL_SENTENCE);
    expect(refusalSentence(refusal(""))).toBe(UNKNOWN_REFUSAL_SENTENCE);
    expect(refusalSentence(refusal("constructor"))).toBe(UNKNOWN_REFUSAL_SENTENCE);
    expect(UNKNOWN_REFUSAL_SENTENCE).toBe("The request was refused, and nothing was changed.");
    // What the details hold is the gateway's sentence, whole; none where it
    // gave none.
    expect(refusalDetail(refusal("name_taken", "The name is taken: choose another."))).toBe("The name is taken: choose another.");
    expect(refusalDetail(refusal("not_offered"))).toBeNull();
  });

  it("tells a change that was approved and then refused when it was carried out from every other ended decision", () => {
    const closed = (state?: unknown, kind = "decision_closed"): IdentityRefusal => ({ kind, retryable: false, detail: "", data: state === undefined ? {} : { state } });
    // The operation's read of such a change: the decision is closed, in the state of a refusal when it was carried out.
    expect(refusedWhenCarriedOut(closed("execution_refused"))).toBe(true);
    // A closed decision of another state, or of none, is not one: nothing says that it was approved.
    for (const state of ["rejected", "expired", "withdrawn", "approved", "", undefined, true]) expect(refusedWhenCarriedOut(closed(state)), String(state)).toBe(false);
    // Nor is another refusal that happens to carry the state.
    expect(refusedWhenCarriedOut(closed("execution_refused", "unsupported"))).toBe(false);
    expect(refusedWhenCarriedOut(closed("execution_refused", "decision_open"))).toBe(false);
  });

  it("says of a change of labels that only a person's decision makes the label the gateway named, as one the agent would carry, in one sentence that gives no advice", () => {
    const needs = (key?: unknown, kind = "authority_field_needs_approval", field?: string): IdentityRefusal =>
      ({ kind, retryable: false, detail: "", data: key === undefined ? {} : { key }, ...(field ? { field } : {}) });
    // One sentence, whatever the save did: the label the gateway names is one the agent would carry after the save,
    // which is not always one the person touched, so the sentence says that and no more.
    const named = labelNeedsDecisionWords(needs("team"));
    expect(named).toBe("This save changes labels that are set only with a person's approval: after it the agent would carry \"team\". Nothing was changed.");
    // It never says to leave a label out, carries no token of the kind, and says that nothing was changed.
    expect(named).not.toMatch(/[Ll]eave it out/);
    expect(named).not.toMatch(/authority_field|needs_approval/);
    expect(named).toMatch(/Nothing was changed\.$/);
    // The key is said as the gateway gave it, in quotes.
    expect(labelNeedsDecisionWords(needs("Tier"))).toBe("This save changes labels that are set only with a person's approval: after it the agent would carry \"Tier\". Nothing was changed.");
    // No key, an empty one, one that is no text: nothing is said by it, and the kind's own sentence stands.
    for (const key of [undefined, "", "  ", 3, null, ["team"]]) expect(labelNeedsDecisionWords(needs(key)), String(key)).toBeNull();
    // Another kind that carries a key, and a refusal at a field, are not this refusal.
    expect(labelNeedsDecisionWords(needs("team", "reserved_key"))).toBeNull();
    expect(labelNeedsDecisionWords(needs("team", "authority_field_needs_approval", "set.labels"))).toBeNull();
  });

  it("says what became of a request whose decision ended without the change, by the state the decision closed in", () => {
    const closed = (state?: unknown, kind = "decision_closed"): IdentityRefusal => ({ kind, retryable: false, detail: "", data: state === undefined ? {} : { state } });
    expect(endedRequestWords(closed("execution_refused")))
      .toEqual({ state: "refused_when_carried_out", tone: "crit", alert: true, title: "This change was approved, and then refused when it was carried out", line: "Nothing was changed." });
    expect(endedRequestWords(closed("rejected")))
      .toEqual({ state: "rejected", tone: "warn", alert: false, title: "This change was declined", line: "Nothing was changed." });
    expect(endedRequestWords(closed("expired")))
      .toEqual({ state: "expired", tone: "warn", alert: false, title: "Nobody approved or declined this change before its deadline", line: "Nothing was changed. Ask again if the change is still wanted." });
    expect(endedRequestWords(closed("withdrawn")))
      .toEqual({ state: "withdrawn", tone: "neutral", alert: false, title: "The request is withdrawn", line: "Nothing changed." });
    // A state this console has no words for, no state, and another refusal that carries one: nothing is said by it.
    for (const state of ["approved", "open", "", undefined, 3]) expect(endedRequestWords(closed(state)), String(state)).toBeNull();
    for (const state of ["rejected", "expired", "withdrawn", "execution_refused"]) expect(endedRequestWords(closed(state, "decision_open")), state).toBeNull();
    // No sentence names the state's token, and each says that nothing changed.
    for (const state of ["rejected", "expired", "withdrawn", "execution_refused"]) {
      const words = endedRequestWords(closed(state))!;
      expect(`${words.title} ${words.line}`).not.toMatch(/_|decision_closed/);
      expect(words.line).toMatch(/^Nothing (was )?changed\./);
    }
  });
});

describe("an outcome in words", () => {
  const done = (state: string, extra: Record<string, unknown> = {}) =>
    parseIdentityOutcome({ outcome: "done", operation_id: "human.x.r", agents: [{ name: "scout", state, ...extra }] })!;

  it("says what became of an instructions change", () => {
    expect(instructionOutcomeWords(undefined)).toBeNull();
    expect(instructionOutcomeWords({ kind: "applies_at_next_run" })).toContain("reach the agent at its next run");
    expect(instructionOutcomeWords({ kind: "applies_at_next_run" })).toContain("never rewritten");
    expect(instructionOutcomeWords({ kind: "applies_after_compaction" })).toContain("after its next compaction");
    expect(instructionOutcomeWords({ kind: "unchanged" })).toBe("The instructions are unchanged.");
    const reasons: Record<string, string> = {
      prepared_authorization_required: "governed",
      slot_limit_exceeded: "as many instruction records as it can",
      active_set_budget_exceeded: "as large together as they can be",
      lowering_unavailable: "model cannot be given the change",
      body_too_large: "larger than one instruction record holds",
      record_unavailable: "records it at its next start",
    };
    for (const [reason, words] of Object.entries(reasons)) {
      const said = instructionOutcomeWords({ kind: "applies_at_next_session", reason });
      expect(said).toContain("at its next new conversation");
      expect(said).toContain(words);
      expect(said).not.toContain(reason);
    }
    // A reason this console does not know: the outcome without a reason.
    expect(instructionOutcomeWords({ kind: "applies_at_next_session", reason: "later_reason" }))
      .toBe("The new instructions reach the agent at its next new conversation.");
  });

  it("says a create, its owed seat, and each state of a change", () => {
    expect(seatWords("seated")).toBeNull();
    expect(seatWords("owed")).toContain("has not started yet");
    expect(outcomeWords("create", done("committed", { seat: "seated" }), "Scout")).toMatchObject({ tone: "ok", title: "Scout is created" });
    const owed = outcomeWords("create", done("committed", { seat: "owed" }), "Scout");
    expect(owed.lines.join(" ")).toContain("has not started yet");
    expect(owed.lines.join(" ")).not.toContain("owed");
    const updated = outcomeWords("update", done("committed", { instructions: { kind: "applies_at_next_run" } }), "Scout");
    expect(updated.title).toBe("Scout is updated");
    expect(updated.lines.join(" ")).toContain("at its next run");
    expect(outcomeWords("update", done("committed"), "Scout").lines).toEqual([]);
    for (const build_release of ["deferred", "blocked"]) {
      const result = outcomeWords("update", done("committed", { build_release }), "Scout");
      expect(result.tone).toBe("warn");
      expect(result.lines.join(" ")).toContain("Settings saved.");
    }
    expect(outcomeWords("update", done("committed", { build_release: "future" }), "Scout").lines).toEqual([]);
    expect(outcomeWords("archive", done("archived"), "Scout").title).toBe("Scout is archived");
    expect(outcomeWords("archive", done("archiving"), "Scout").title).toBe("Scout is stopping");
    expect(outcomeWords("unarchive", done("restored"), "Scout").title).toBe("Scout is back");
    const removed = outcomeWords("remove", done("removed"), "Scout");
    expect(removed.title).toBe("Scout is removed");
    expect(removed.lines.join(" ")).toContain("can never be used again");
    expect(outcomeWords("remove", done("retiring"), "Scout").lines.join(" ")).toContain("can never be used again");
    expect(outcomeWords("create", parseIdentityOutcome({ outcome: "pending_preparation", operation_id: "x", agents: [{ name: "scout", state: "pending_preparation" }] })!, "Scout"))
      .toMatchObject({ tone: "warn", title: "Scout is being prepared" });
    const pending = outcomeWords("create", parseIdentityOutcome({ outcome: "pending_decision", operation_id: "x", decision_id: "d", deadline_ms: 9 })!, "Scout");
    expect(pending.title).toBe("This change is waiting for approval");
    expect(pending.lines.join(" ")).toContain("cannot approve your own request");
  });

  it("says who asked and the consent in words", () => {
    const name = (key: string) => (key === 'principal:["human","example","dana"]' ? "dana" : key);
    expect(requesterWords({ requesterKind: "agent", requester: "helper", atMs: 1, consentForm: "allowed" }, name)).toEqual({ kind: "agent", identity: "helper" });
    // A person is named, and the person's key is not carried on.
    expect(requesterWords({ requesterKind: "human", requester: 'principal:["human","example","dana"]', atMs: 1, consentForm: "decided" }, name))
      .toEqual({ kind: "person", name: "dana" });
    expect(requesterWords({ requesterKind: "host", requester: "console", atMs: 1, consentForm: "allowed" }, name)).toEqual({ kind: "host", words: "This console" });
    expect(requesterWords({ requesterKind: "host", requester: "ops", atMs: 1, consentForm: "allowed" }, name)).toEqual({ kind: "host", words: "The host (ops)" });
    expect(consentWords("allowed")).toBe("Allowed by the host's rules");
    expect(consentWords("decided")).toBe("Approved by a person");
    expect(consentWords("later_form")).toBe("later_form");
  });

  it("shows an agent by its display name, or by its name in words where it has none", () => {
    expect(agentShownName({ name: "warden", displayName: "The warden" })).toBe("The warden");
    // An agent without a display name reads as the roster names it, never
    // by the raw name.
    expect(agentShownName({ name: "night-desk" })).toBe("Night desk");
    expect(agentShownName({ name: "router:main" }))
      .toBe(agentDisplayTitle({ label: "router:main", identity: "router:main", member_id: "router:main", agent_id: "router:main" }));
    // A display name is shown as the gateway gives it.
    expect(agentShownName({ name: "night-desk", displayName: "night-desk" })).toBe("night-desk");
  });

  it("asks before a change of the whole agent, and says a removal is for good", () => {
    const remove = agentChangeConfirmWords("remove", "Scout");
    expect(remove.question).toBe("Remove Scout for good?");
    expect(remove.consequence).toContain("can never be used again");
    expect(remove.consequence).toContain("Archive is the reversible choice");
    expect(agentChangeConfirmWords("archive", "Scout").consequence).toContain("keeps its name");
    expect(agentChangeConfirmWords("unarchive", "Scout").confirm).toBe("Unarchive");
  });

  it("says before an archive and a removal that the agent's last conversation is harvested", () => {
    // An agent that is archived or removed leaves as any agent leaves: its
    // last conversation is harvested and distilled. An unarchive harvests
    // nothing.
    const harvest = "Its last conversation is harvested and distilled, as for any agent that leaves the team.";
    expect(agentChangeConfirmWords("archive", "Scout").consequence).toContain(harvest);
    expect(agentChangeConfirmWords("remove", "Scout").consequence).toContain(harvest);
    expect(agentChangeConfirmWords("unarchive", "Scout").consequence).not.toContain("harvest");
  });

  it("says after an archive, beside what the agent keeps, that its last conversation is harvested", () => {
    // The result of an archive says what the agent keeps. It never says
    // that alone: the conversation it keeps is harvested and distilled as
    // the agent leaves the team.
    const harvest = "Its last conversation is harvested and distilled, as for any agent that leaves the team.";
    const archived = outcomeWords("archive", done("archived"), "Scout");
    expect(archived.lines[0]).toBe("It keeps its name, its record, its conversation and its memory. Messages to it are refused until it is unarchived.");
    expect(archived.lines).toContain(harvest);
    // No other outcome says that anything is kept, and none says a harvest.
    for (const [change, state] of [["archive", "archiving"], ["unarchive", "restored"], ["remove", "retiring"], ["remove", "removed"], ["update", "committed"]] as const) {
      const words = outcomeWords(change, done(state), "Scout");
      expect(words.lines.join(" ")).not.toMatch(/harvest|keeps its/);
    }
  });

  it("says before the removal of an agent that waits for its host that it never started", () => {
    // An agent whose host has not finished preparing it has no member: it
    // has no conversation to harvest, and an archive is no choice for it.
    // The removal is still for good, and its name is still spent.
    const waiting = agentChangeConfirmWords("remove", "The porter", { waiting: true });
    expect(waiting.question).toBe("Remove The porter for good?");
    expect(waiting.confirm).toBe("Remove for good");
    expect(waiting.consequence).toBe("It never started: its host has not finished preparing it, so it has no conversation and nothing was run for it. Its name can never be used again, and this cannot be undone.");
    expect(waiting.consequence).not.toMatch(/harvest|Archive|schedule/);
    // An agent that has a member, or had one, is asked as before, whatever
    // is said of waiting; so is every other change.
    const seated = agentChangeConfirmWords("remove", "Scout");
    expect(agentChangeConfirmWords("remove", "Scout", { waiting: false })).toEqual(seated);
    expect(seated.consequence).toContain("Its last conversation is harvested");
    expect(agentChangeConfirmWords("archive", "Scout", { waiting: true })).toEqual(agentChangeConfirmWords("archive", "Scout"));
    expect(agentChangeConfirmWords("unarchive", "Scout", { waiting: true })).toEqual(agentChangeConfirmWords("unarchive", "Scout"));
  });

  it("says before the removal of an archived agent that its last conversation was harvested at its archive", () => {
    // An archived agent left the team at its archive: its last conversation
    // was harvested and distilled then, and its removal harvests nothing.
    // The question never says a harvest that will not run.
    const archived = agentChangeConfirmWords("remove", "Scout", { archived: true });
    expect(archived.question).toBe("Remove Scout for good?");
    expect(archived.confirm).toBe("Remove for good");
    expect(archived.consequence).toBe("Its name can never be used again, and this cannot be undone. Its last conversation was already harvested and distilled when it was archived. Left archived, it keeps its name, its record, its conversation and its memory, and you can bring it back.");
    expect(archived.consequence).not.toContain("is harvested");
    // It is archived already: an archive is no choice to name.
    expect(archived.consequence).not.toContain("Archive is the reversible choice");
    // An agent that is not archived is asked as before, whatever is said of
    // it; so is every other change.
    const seated = agentChangeConfirmWords("remove", "Scout");
    expect(agentChangeConfirmWords("remove", "Scout", { archived: false })).toEqual(seated);
    expect(seated.consequence).toContain("Its last conversation is harvested and distilled, as for any agent that leaves the team.");
    expect(seated.consequence).toContain("Archive is the reversible choice");
    expect(seated.consequence).not.toContain("already harvested");
    expect(agentChangeConfirmWords("archive", "Scout", { archived: true })).toEqual(agentChangeConfirmWords("archive", "Scout"));
    expect(agentChangeConfirmWords("unarchive", "Scout", { archived: true })).toEqual(agentChangeConfirmWords("unarchive", "Scout"));
    // An agent that waits for its host never started, whatever else is said.
    expect(agentChangeConfirmWords("remove", "Scout", { waiting: true, archived: true })).toEqual(agentChangeConfirmWords("remove", "Scout", { waiting: true }));
  });
});

describe("who reaches an agent and how it runs", () => {
  it("reads both from a record only where the record says so", () => {
    const family = createScriptedIdentityFamily();
    family.seed({ name: "clerk", profile: "worker", addressability: "internal_only", runtime_mode_override: "turn_driven" });
    const clerk = parseAgentRecord(family.handle("meta/identity/get", { name: "clerk" }).result);
    expect(clerk).toMatchObject({ addressability: "internal_only", runtimeMode: "turn_driven" });
    // An agent that can be messaged and runs as its profile says: its
    // record writes neither, and the console reads neither.
    const warden = parseAgentRecord(family.handle("meta/identity/get", { name: "warden" }).result);
    expect(warden !== null && "addressability" in warden).toBe(false);
    expect(warden !== null && "runtimeMode" in warden).toBe(false);
    // A page of the list carries both the same way.
    const page = parseAgentPage(family.handle("meta/identity/list", {}).result);
    expect(page.agents.find((agent) => agent.name === "clerk")).toMatchObject({ addressability: "internal_only", runtimeMode: "turn_driven" });
    // The form opens on what the record says.
    expect(editDraftOf(clerk!)).toMatchObject({ addressability: "internal_only", runtimeMode: "turn_driven" });
    expect(editDraftOf(warden!)).toMatchObject({ addressability: "addressable", runtimeMode: "" });
  });

  it("writes both on a create only when they are not the default, and on an update only when they changed", () => {
    const draft = { profile: "worker", name: "clerk", displayName: "", instructions: "", firstMessage: "", peers: [], addressability: "addressable", runtimeMode: "" };
    expect(createAgentsRequest(draft)).toEqual({ agents: [{ name: "clerk", profile: "worker" }] });
    expect(createAgentsRequest({ ...draft, addressability: "internal_only", runtimeMode: "autonomous_host" }))
      .toEqual({ agents: [{ name: "clerk", profile: "worker", addressability: "internal_only", runtime_mode_override: "autonomous_host" }] });

    const open = record();
    const same = updateAgentRequest(open, editDraftOf(open));
    expect(same).toMatchObject({ changed: false, request: { set: {} } });
    const changed = updateAgentRequest(open, { ...editDraftOf(open), addressability: "internal_only", runtimeMode: "turn_driven" });
    expect(changed).toMatchObject({
      changed: true,
      request: { name: "keeper", expected_spec_digest: DIGEST, set: { addressability: "internal_only", runtime_mode_override: "turn_driven" } },
    });
    // Back to an agent that can be messaged: the wire's own word for it.
    const internal = record({ addressability: "internal_only", runtimeMode: "turn_driven" });
    expect(updateAgentRequest(internal, { ...editDraftOf(internal), addressability: "addressable" }))
      .toMatchObject({ changed: true, request: { set: { addressability: "addressable" } } });
    expect(updateAgentRequest(internal, { ...editDraftOf(internal), runtimeMode: "autonomous_host" }))
      .toMatchObject({ changed: true, request: { set: { runtime_mode_override: "autonomous_host" } } });
    // An update cannot hand the way an agent runs back to its profile: a
    // form that names none sets none.
    const handedBack = updateAgentRequest(internal, { ...editDraftOf(internal), runtimeMode: "" });
    expect(handedBack).toMatchObject({ changed: false, request: { set: {} } });
  });

  it("says both in words, offers the choices a form lists, and names the form field of a refusal", () => {
    expect(reachWords(undefined)).toBe("Can receive messages");
    expect(reachWords("addressable")).toBe("Can receive messages");
    expect(reachWords("internal_only")).toBe("Internal only");
    expect(runModeWords(undefined)).toBe("As its profile says");
    expect(runModeWords("autonomous_host")).toBe("On its own");
    expect(runModeWords("turn_driven")).toBe("Turn by turn");
    // A value a later gateway writes reads in words, never as a token.
    expect(runModeWords("later_mode")).toBe("Later mode");
    expect(REACH_CHOICES.map((choice) => [choice.value, choice.label]))
      .toEqual([["addressable", "Can receive messages"], ["internal_only", "Internal only"]]);
    expect(RUN_MODE_CHOICES.map((choice) => [choice.value, choice.label]))
      .toEqual([["", "As its profile says"], ["autonomous_host", "On its own"], ["turn_driven", "Turn by turn"]]);
    for (const choice of [...REACH_CHOICES, ...RUN_MODE_CHOICES]) {
      expect(choice.hint).toMatch(/^[A-Z].*\.$/);
      expect(`${choice.label} ${choice.hint}`).not.toMatch(/_|addressab|autonomous|turn.driven|\bhost\b/i);
    }
    expect(refusalFormField("create", "agents[0].addressability")).toBe("addressability");
    expect(refusalFormField("create", "agents[0].runtime_mode_override")).toBe("runtime_mode");
    expect(refusalFormField("update", "set.addressability")).toBe("addressability");
    expect(refusalFormField("update", "set.runtime_mode_override")).toBe("runtime_mode");
  });
});

describe("what a change did to an agent's schedules", () => {
  const followed = (effect: string, schedules: Array<{ schedule_id: string; name?: string }>, extra: Record<string, unknown> = {}) => {
    const outcome = parseIdentityOutcome({
      outcome: "done",
      operation_id: "human.x.r",
      agents: [{ name: "scout", state: "archived", schedules: { effect, count: schedules.length, schedules, ...extra } }],
    });
    return outcome && outcome.outcome === "done" ? outcome.agents[0]!.schedules : undefined;
  };
  const morning = { schedule_id: "sched-01", name: "Morning report" };
  const weekly = { schedule_id: "sched-02", name: "Weekly digest" };
  const unnamed = { schedule_id: "sched-03" };

  it("reads the member of a first answer and says it with the schedules' names", () => {
    expect(followed("paused", [morning, weekly])).toEqual({
      effect: "paused",
      count: 2,
      schedules: [{ scheduleId: "sched-01", name: "Morning report" }, { scheduleId: "sched-02", name: "Weekly digest" }],
      incomplete: false,
    });
    expect(schedulesWords(followed("paused", [morning]))).toEqual(["Its schedule Morning report is paused until it is unarchived."]);
    expect(schedulesWords(followed("paused", [morning, weekly])))
      .toEqual(["Its 2 schedules are paused until it is unarchived: Morning report, Weekly digest."]);
    expect(schedulesWords(followed("resumed", [morning]))).toEqual(["Its schedule Morning report runs again."]);
    expect(schedulesWords(followed("resumed", [morning, weekly]))).toEqual(["Its 2 schedules run again: Morning report, Weekly digest."]);
    expect(schedulesWords(followed("ended", [morning]))).toEqual(["Its schedule Morning report is ended."]);
    expect(schedulesWords(followed("ended", [morning, weekly]))).toEqual(["Its 2 schedules are ended: Morning report, Weekly digest."]);
    // A schedule without a name is counted, never shown by its id.
    expect(schedulesWords(followed("ended", [morning, unnamed, weekly])))
      .toEqual(["Its 3 schedules are ended: Morning report, Weekly digest and 1 without a name."]);
    expect(schedulesWords(followed("paused", [unnamed]))).toEqual(["Its schedule is paused until it is unarchived."]);
    expect(schedulesWords(followed("paused", [unnamed, { schedule_id: "sched-04" }]))).toEqual(["Its 2 schedules are paused until it is unarchived."]);
    for (const effect of ["paused", "resumed", "ended"]) {
      expect(schedulesWords(followed(effect, [morning, unnamed])).join(" ")).not.toMatch(/sched-0\d|_/);
    }
    // A change that had no schedule to follow, an answer without the
    // member (a superseded change, a launch without schedules) and an effect this
    // console does not know say nothing.
    expect(schedulesWords(followed("paused", []))).toEqual([]);
    expect(schedulesWords(undefined)).toEqual([]);
    expect(schedulesWords(followed("rescheduled", [morning]))).toEqual([]);
    const plain = parseIdentityOutcome({ outcome: "done", operation_id: "x", agents: [{ name: "scout", state: "archived" }] });
    expect(plain && plain.outcome === "done" ? "schedules" in plain.agents[0]! : true).toBe(false);
  });

  it("says the count where the answer lists no schedule, or fewer than it counts", () => {
    // An answer may state the effect and the count and list no schedule, or
    // not every one it counts: the count is said, a name only where the
    // answer gives one, and a schedule that is not listed is never said to
    // have no name.
    const counted = (effect: string, count: number, schedules?: Array<{ schedule_id: string; name?: string }>) => {
      const outcome = parseIdentityOutcome({
        outcome: "done",
        operation_id: "human.x.r",
        agents: [{ name: "scout", state: "archived", schedules: { effect, count, ...(schedules ? { schedules } : {}) } }],
      });
      return outcome && outcome.outcome === "done" ? outcome.agents[0]!.schedules : undefined;
    };
    expect(counted("paused", 3)).toEqual({ effect: "paused", count: 3, schedules: [], incomplete: false });
    expect(schedulesWords(counted("paused", 3))).toEqual(["Its 3 schedules are paused until it is unarchived."]);
    expect(schedulesWords(counted("paused", 3, []))).toEqual(["Its 3 schedules are paused until it is unarchived."]);
    expect(schedulesWords(counted("resumed", 1))).toEqual(["Its schedule runs again."]);
    expect(schedulesWords(counted("ended", 2))).toEqual(["Its 2 schedules are ended."]);
    expect(schedulesWords(counted("ended", 3, [morning]))).toEqual(["Its 3 schedules are ended: Morning report and 2 more."]);
    expect(schedulesWords(counted("ended", 4, [morning, unnamed])))
      .toEqual(["Its 4 schedules are ended: Morning report, 1 without a name and 2 more."]);
    expect(schedulesWords(counted("paused", 3, [unnamed]))).toEqual(["Its 3 schedules are paused until it is unarchived."]);
  });

  it("says when not every schedule could be followed", () => {
    expect(schedulesWords(followed("paused", [morning], { incomplete: true }))).toEqual([
      "Its schedule Morning report is paused until it is unarchived.",
      "Not every schedule could be changed. Try again to follow the rest.",
    ]);
    expect(schedulesWords(followed("ended", [], { incomplete: true }))).toEqual(["Its schedules could not be changed. Try again to follow them."]);
    expect(followed("paused", [morning], { incomplete: true })?.incomplete).toBe(true);
    // Only `true` says so.
    expect(followed("paused", [morning], { incomplete: "yes" })?.incomplete).toBe(false);
  });

  it("says a change's outcome with what became of the schedules, the ids apart", () => {
    const outcome = parseIdentityOutcome({
      outcome: "done",
      operation_id: "human.x.r",
      agents: [{ name: "scout", state: "archived", schedules: { effect: "paused", count: 2, schedules: [morning, unnamed] } }],
    })!;
    const words = outcomeWords("archive", outcome, "Scout");
    expect(words.title).toBe("Scout is archived");
    expect(words.lines).toContain("Its 2 schedules are paused until it is unarchived: Morning report and 1 without a name.");
    expect(words.lines.join(" ")).not.toContain("sched-0");
  });

  it("offers a retry for the latest partial result", () => {
    const attempt = (schedules?: object) => parseIdentityOutcome({
      outcome: "done",
      operation_id: "human.x.r",
      agents: [{ name: "scout", state: "archived", schedules }],
    })!;
    expect(schedulesOweRetry(attempt({ effect: "paused", count: 0, incomplete: true }))).toBe(true);
    const partial = attempt({ effect: "paused", count: 1, schedules: [morning], incomplete: true });
    expect(schedulesOweRetry(partial)).toBe(true);
    expect(outcomeWords("archive", partial, "Scout")).toMatchObject({ title: "Scout is archived", tone: "warn" });
    const complete = attempt({ effect: "paused", count: 2, schedules: [morning, weekly] });
    expect(schedulesOweRetry(complete)).toBe(false);
    expect(outcomeWords("archive", complete, "Scout").tone).toBe("ok");
    expect(schedulesOweRetry(attempt())).toBe(false);
  });

  it("retries schedules only while the recorded change still applies", () => {
    const family = createScriptedIdentityFamily();
    family.seed({ name: "scout", profile: "worker" });
    family.setSchedules("scout", [
      { schedule_id: "sched-01", name: "Morning report" },
      { schedule_id: "sched-02", name: "Weekly digest", state: "paused_by_name" },
      { schedule_id: "sched-03" },
    ]);
    const digest = () => family.handle("meta/identity/get", { name: "scout" }).result.spec_digest;
    const archive = { request_id: "a-1", name: "scout", expected_spec_digest: digest() };
    const first = family.handle("meta/identity/archive", archive).result;
    // An archive pauses the schedules that run; one somebody paused by name
    // is left as it is.
    expect(first.agents[0].schedules).toEqual({
      effect: "paused", count: 2, schedules: [{ schedule_id: "sched-01", name: "Morning report" }, { schedule_id: "sched-03" }],
    });
    const again = family.handle("meta/identity/archive", archive).result;
    expect(again.agents[0].schedules).toEqual(first.agents[0].schedules);
    expect(again.agents[0].state).toBe(first.agents[0].state);
    // An unarchive resumes exactly the schedules the archive paused.
    const back = family.handle("meta/identity/unarchive", { request_id: "u-1", name: "scout", expected_spec_digest: digest() }).result;
    expect(back.agents[0].schedules.effect).toBe("resumed");
    expect(back.agents[0].schedules.schedules.map((schedule: { schedule_id: string }) => schedule.schedule_id)).toEqual(["sched-01", "sched-03"]);
    expect(family.schedulesOf("scout").map((schedule: { state: string }) => schedule.state)).toEqual(["active", "paused_by_name", "active"]);
    const stale = family.handle("meta/identity/archive", archive).result;
    expect(stale.agents[0].schedules).toBeUndefined();
    expect(family.schedulesOf("scout")[0].state).toBe("active");
    // A removal ends every one. A pass that cannot read one says so, and
    // the same request asked again follows the rest.
    family.failSchedulesAfter("scout", 1);
    const remove = { request_id: "r-1", name: "scout", expected_spec_digest: digest() };
    const removed = family.handle("meta/identity/remove", remove).result;
    expect(removed.agents[0].schedules).toMatchObject({ effect: "ended", count: 1, incomplete: true });
    expect(family.schedulesOf("scout")).toHaveLength(2);
    expect(family.handle("meta/identity/remove", remove).result.agents[0].schedules).toMatchObject({ effect: "ended", count: 2 });
    expect(family.schedulesOf("scout")).toHaveLength(0);
    // A family that is given no schedules says nothing of them.
    const plain = createScriptedIdentityFamily();
    const warden = plain.handle("meta/identity/get", { name: "warden" }).result.spec_digest;
    expect("schedules" in plain.handle("meta/identity/archive", { request_id: "a-2", name: "warden", expected_spec_digest: warden }).result.agents[0]).toBe(false);
  });
});

describe("what a change would do to an agent's schedules", () => {
  const morning = { schedule_id: "sched-01", name: "Morning report" };
  const weekly = { schedule_id: "sched-02", name: "Weekly digest" };
  const unnamed = { schedule_id: "sched-03" };
  const planned = (effect: string, schedules: Array<{ schedule_id: string; name?: string }> | undefined, extra: Record<string, unknown> = {}) =>
    parseChangePlan({ outcome: "allow", schedules: { effect, ...(schedules ? { count: schedules.length, schedules } : {}), ...extra } })?.schedules;

  it("reads from a plan the schedules its change would take with it", () => {
    // The plan of an archive, an unarchive and a removal carries the
    // schedules the change would take with it, in the member a change's
    // first answer carries them in.
    expect(parseChangePlan({ outcome: "allow", change: "archive", schedules: { effect: "paused", count: 2, schedules: [morning, unnamed] } })).toEqual({
      outcome: "allow",
      schedules: {
        effect: "paused",
        count: 2,
        schedules: [{ scheduleId: "sched-01", name: "Morning report" }, { scheduleId: "sched-03" }],
        incomplete: false,
      },
    });
    // A plan that says nothing of schedules, or nothing this console can
    // read, reads none: the member is absent, never empty.
    for (const plain of [{ outcome: "allow" }, { outcome: "allow", schedules: "none" }, { outcome: "allow", schedules: { count: 2 } }]) {
      const read = parseChangePlan(plain);
      expect(read).toEqual({ outcome: "allow" });
      expect(read !== null && "schedules" in read).toBe(false);
    }
  });

  it("says before a change what it will do to the agent's schedules", () => {
    // The words of the result, in the question's tense: the count, what
    // will be done, and which by name.
    expect(plannedSchedulesWords(planned("paused", [morning]))).toBe("Its schedule Morning report will be paused until it is unarchived.");
    expect(plannedSchedulesWords(planned("paused", [morning, weekly])))
      .toBe("Its 2 schedules will be paused until it is unarchived: Morning report, Weekly digest.");
    expect(plannedSchedulesWords(planned("resumed", [morning]))).toBe("Its schedule Morning report will run again.");
    expect(plannedSchedulesWords(planned("resumed", [morning, weekly]))).toBe("Its 2 schedules will run again: Morning report, Weekly digest.");
    expect(plannedSchedulesWords(planned("ended", [morning]))).toBe("Its schedule Morning report will be ended.");
    expect(plannedSchedulesWords(planned("ended", [morning, weekly]))).toBe("Its 2 schedules will be ended: Morning report, Weekly digest.");
    // A schedule without a name is counted, never shown by its id.
    expect(plannedSchedulesWords(planned("ended", [morning, unnamed, weekly])))
      .toBe("Its 3 schedules will be ended: Morning report, Weekly digest and 1 without a name.");
    expect(plannedSchedulesWords(planned("paused", [unnamed]))).toBe("Its schedule will be paused until it is unarchived.");
    expect(plannedSchedulesWords(planned("resumed", [unnamed, { schedule_id: "sched-04" }]))).toBe("Its 2 schedules will run again.");
    // A plan that counts schedules it does not list (the list withheld,
    // whole or in part): the count, the listed ones by name, the others as
    // so many more.
    expect(plannedSchedulesWords(planned("paused", undefined, { count: 3 }))).toBe("Its 3 schedules will be paused until it is unarchived.");
    expect(plannedSchedulesWords(planned("resumed", undefined, { count: 1 }))).toBe("Its schedule will run again.");
    expect(plannedSchedulesWords(planned("ended", [morning], { count: 3 }))).toBe("Its 3 schedules will be ended: Morning report and 2 more.");
    expect(plannedSchedulesWords(planned("ended", [morning, unnamed], { count: 4 })))
      .toBe("Its 4 schedules will be ended: Morning report, 1 without a name and 2 more.");
    for (const effect of ["paused", "resumed", "ended"]) {
      expect(plannedSchedulesWords(planned(effect, [morning, unnamed]))).not.toMatch(/sched-0\d|_/);
    }
    // A plan without the member, one that would take no schedule, one whose
    // schedules could not be listed, and an effect this console does not
    // know say nothing.
    expect(plannedSchedulesWords(undefined)).toBeNull();
    expect(plannedSchedulesWords(planned("paused", []))).toBeNull();
    expect(plannedSchedulesWords(planned("ended", [], { incomplete: true }))).toBeNull();
    expect(plannedSchedulesWords(planned("rescheduled", [morning]))).toBeNull();
    // A question never offers to try again: only what the plan lists is said.
    expect(plannedSchedulesWords(planned("paused", [morning], { incomplete: true }))).toBe("Its schedule Morning report will be paused until it is unarchived.");
    // The result's own words are as they were.
    const done = parseIdentityOutcome({
      outcome: "done", operation_id: "x", agents: [{ name: "scout", state: "archived", schedules: { effect: "paused", count: 3, schedules: [morning] } }],
    });
    expect(schedulesWords(done && done.outcome === "done" ? done.agents[0]!.schedules : undefined))
      .toEqual(["Its 3 schedules are paused until it is unarchived: Morning report and 2 more."]);
  });

  it("follows the scripted family: a plan says what the change would take with it and changes no schedule", () => {
    const family = createScriptedIdentityFamily();
    family.seed({ name: "scout", profile: "worker" });
    family.setSchedules("scout", [
      { schedule_id: "sched-01", name: "Morning report" },
      { schedule_id: "sched-02", name: "Weekly digest", state: "paused_by_name" },
      { schedule_id: "sched-03" },
    ]);
    const digest = () => family.handle("meta/identity/get", { name: "scout" }).result.spec_digest;
    const states = () => family.schedulesOf("scout").map((schedule: { state: string }) => schedule.state);
    let asked = 0;
    const ask = (change: string, expected: string = digest()) => {
      asked += 1;
      return family.handle("meta/identity/plan", { change, request_id: `plan-${asked}`, name: "scout", expected_spec_digest: expected });
    };
    // An archive would pause the schedules that run; one somebody paused by
    // name would be left as it is. A removal would end every one.
    const archive = ask("archive").result;
    expect(archive.outcome).toBe("allow");
    expect(archive.schedules).toEqual({
      effect: "paused", count: 2, schedules: [{ schedule_id: "sched-01", name: "Morning report" }, { schedule_id: "sched-03" }],
    });
    expect(ask("remove").result.schedules).toEqual({
      effect: "ended",
      count: 3,
      schedules: [{ schedule_id: "sched-01", name: "Morning report" }, { schedule_id: "sched-02", name: "Weekly digest" }, { schedule_id: "sched-03" }],
    });
    // A plan is judged as its change would be: an agent that is not
    // archived has nothing to unarchive, and another digest is stale.
    expect(ask("unarchive").error.data.kind).toBe("not_archived");
    expect(ask("archive", "sha256:other").error.data.kind).toBe("stale_spec");
    // Asking changed nothing: no schedule, not the agent, and no pass over
    // the schedules was used up.
    family.failSchedulesAfter("scout", 1);
    expect(ask("archive").result.schedules.count).toBe(2);
    expect(states()).toEqual(["active", "paused_by_name", "active"]);
    expect(family.agents.get("scout").archived).toBe(false);
    expect(family.calls.filter((call: { method: string }) => call.method === "meta/identity/archive")).toEqual([]);
    const archived = family.handle("meta/identity/archive", { request_id: "a-1", name: "scout", expected_spec_digest: digest() }).result;
    expect(archived.agents[0].schedules).toMatchObject({ effect: "paused", count: 1, incomplete: true });
    family.handle("meta/identity/archive", { request_id: "a-1", name: "scout", expected_spec_digest: digest() });
    expect(states()).toEqual(["paused_for_target", "paused_by_name", "paused_for_target"]);
    // An unarchive would resume exactly the schedules the archive paused.
    expect(ask("unarchive").result.schedules).toEqual({
      effect: "resumed", count: 2, schedules: [{ schedule_id: "sched-01", name: "Morning report" }, { schedule_id: "sched-03" }],
    });
    expect(states()).toEqual(["paused_for_target", "paused_by_name", "paused_for_target"]);
    // A family that is given no schedules plans none, and the plan of an
    // update says nothing of schedules either way.
    const plain = createScriptedIdentityFamily();
    const warden = plain.handle("meta/identity/get", { name: "warden" }).result.spec_digest;
    const plainPlan = plain.handle("meta/identity/plan", { change: "archive", request_id: "p-1", name: "warden", expected_spec_digest: warden }).result;
    expect(plainPlan.outcome).toBe("allow");
    expect("schedules" in plainPlan).toBe(false);
    const update = family.handle("meta/identity/plan", { change: "update", request_id: "p-2", name: "scout", expected_spec_digest: digest(), set: { display_name: "Scout" } }).result;
    expect("schedules" in update).toBe(false);
  });
});

describe("what a host's preparation of its agents refuses", () => {
  const refusal = (kind: string, data: Record<string, unknown> = {}, detail = "") => ({ kind, retryable: false, detail, data });

  it("says a move into a profile whose agents the host prepares in words of its own", () => {
    // The move is refused `unsupported` with a feature of its own. It is no
    // matter of versions: the profile's agents are prepared before their
    // first use, and this one was not.
    const moved = refusalSentence(refusal("unsupported", { feature: "move_into_prepared_profile" }));
    expect(moved).toBe("An agent cannot be moved into this profile: its host prepares the agents of this profile before their first use. Create a new agent in this profile instead.");
    expect(moved).not.toMatch(/version|_/);
    // Any other feature, and none, keep the kind's sentence.
    const plain = "This change needs something this version does not support. Leave it out.";
    expect(refusalSentence(refusal("unsupported", { feature: "another feature" }))).toBe(plain);
    expect(refusalSentence(refusal("unsupported"))).toBe(plain);
    // The feature alone says nothing: another kind that carries it keeps its own sentence.
    expect(refusalSentence(refusal("change_denied", { feature: "move_into_prepared_profile" })))
      .toBe("The host's rules do not allow you this change. It was not made, and asking again changes nothing.");
    // The scripted family answers the move, and its plan, in the wire's shape.
    const family = createScriptedIdentityFamily();
    family.setProfileChange("reviewer", "prepared");
    const digest = family.handle("meta/identity/get", { name: "warden" }).result.spec_digest;
    const body = { name: "warden", expected_spec_digest: digest, set: { profile: "reviewer" } };
    for (const answer of [
      family.handle("meta/identity/plan", { change: "update", request_id: "p-1", ...body }),
      family.handle("meta/identity/update", { request_id: "u-1", ...body }),
    ]) {
      expect(answer.error.data).toMatchObject({ kind: "unsupported", field: "set.profile", feature: "move_into_prepared_profile", retryable: false });
      expect(refusalFormField("update", answer.error.data.field)).toBe("profile");
    }
    expect(family.agents.get("warden").profile).toBe("worker");
  });

  it("says a read that could not see the team's open requests as a read to repeat", () => {
    // A get and a list name what is open for each agent. Where the team's
    // held changes cannot be read, the read is refused with the kind a
    // change that cannot be held is refused with: for a read it means
    // "read again", and nothing about a decision or a change.
    const unread = refusal("approval_unavailable", {}, "The mob's held changes could not be read now, so what is open for its agents is not known: read again later.");
    const said = readRefusalSentence(unread);
    expect(said).toBe("The team's open requests could not be read just now, so the console cannot say what waits for its agents. Try again shortly.");
    expect(said).not.toMatch(/decision|approval|nobody|Nothing was made|\bmob\b|_/);
    // A change refused with that kind keeps the change's sentence.
    expect(refusalSentence(unread)).toBe("This host's rules need a person to approve this change, or to be told of it, and that could not be arranged. Nothing was made.");
    // It says neither that nobody can be asked nor that an approval is what is missing: the same kind is given where
    // a rule only has a person told, and where the request could not be recorded just now.
    expect(refusalSentence(unread)).not.toMatch(/nobody|needs a person's approval/);
    // Every other refusal of a read reads as it does anywhere.
    for (const kind of ["identity_unknown", "access_denied", "mob_not_running", "a_kind_of_a_later_gateway"]) {
      expect(readRefusalSentence(refusal(kind))).toBe(refusalSentence(refusal(kind)));
    }
  });
});

describe("a reserved label refused by an edit", () => {
  const reserved = (field: string) => ({
    kind: "reserved_key",
    field,
    retryable: false,
    detail: "The label key is reserved.",
    data: {},
  });

  it("says of a reserved label an edit would set or change that another key is to be used", () => {
    // The refusal names the labels the edit sets: the person picks another key.
    expect(refusalSentence(reserved("set.labels"))).toBe("This label key is reserved by the host. Use another key.");
    expect(refusalFormField("update", "set.labels")).toBe("labels");
    // So does a create, and a refusal that names no field.
    expect(refusalSentence(reserved("agents[0].labels"))).toBe("This label key is reserved by the host. Use another key.");
    expect(refusalSentence({ ...reserved("set.labels"), field: undefined })).toBe("This label key is reserved by the host. Use another key.");
  });

  it("says of a reserved label an edit would remove that it cannot be removed here", () => {
    // The refusal names the labels the edit removes: no other key helps, so
    // the sentence does not offer one. It shows at the same field.
    expect(refusalSentence(reserved("set.labels_remove"))).toBe("This label is reserved by the host and cannot be removed here.");
    expect(refusalSentence(reserved("set.labels_remove"))).not.toContain("Use another key");
    expect(refusalFormField("update", "set.labels_remove")).toBe("labels");
    // Another kind at that position reads as it does anywhere.
    expect(refusalSentence({ ...reserved("set.labels_remove"), kind: "invalid_request" }))
      .toBe(refusalSentence({ ...reserved("set.labels"), kind: "invalid_request" }));
  });
});

describe("a person's part in a change, in one word", () => {
  // A request that waits is sent for approval, or is waiting for approval; what came of it is approved or declined.
  // The sentences below are the ones no other row holds.
  const refused = (kind: string) => ({ kind, retryable: false, detail: "", data: {} });

  it("says approval of a request that waits, and approved or declined of what came of it", () => {
    expect(refusalSentence(refused("decision_open"))).toBe("A request about this agent is already waiting for approval. Wait for its outcome.");
    expect(refusalSentence(refused("decision_not_found"))).toBe("There is no open request to act on. It may have been approved, declined or withdrawn already.");
    expect(consentWords("decided")).toBe("Approved by a person");
    expect(consentWords("imported")).toBe("Approved outside this team and carried in by its host");
    const waits = outcomeWords("update", { outcome: "pending_decision", operationId: "op-1", decisionId: "decision-1", deadlineMs: 1 }, "Scout");
    expect(waits.title).toBe("This change is waiting for approval");
    expect(waits.lines).toEqual(["Nothing has changed yet. The request is waiting for approval, and you cannot approve your own request."]);
    // None of them says "decision", "decide" or "decided" of a person.
    for (const sentence of [refusalSentence(refused("decision_open")), refusalSentence(refused("decision_not_found")), consentWords("decided"), consentWords("imported"), waits.title, ...waits.lines]) {
      expect(sentence).not.toMatch(/decision|decide/i);
    }
  });
});
