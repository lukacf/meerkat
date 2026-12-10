import assert from "node:assert/strict";
import test from "node:test";

import { TOOL_HAND_BACK_NOTE, __accessTest } from "./AccessPanel";
import { TOOL_HAND_BACK_ACTION, accessActionLabel, isKnownAccessAction } from "../lib/access-actions";

const {
  parseListInput,
  formatListInput,
  parseLabelSelectorInput,
  formatLabelSelectorInput,
  summarizeRuleSubjects,
  summarizeRuleResources,
  ruleFromDraft,
  draftFromRule,
  emptyRuleDraft,
  ruleTitle,
  ruleDeleteConfirmText,
  ruleUnitsWords,
  ruleUnitsHint,
} = __accessTest;

test("list inputs round-trip through comma separated text", () => {
  assert.deepEqual(parseListInput(" alice@example.com,, bob@example.com \n carol@x "), [
    "alice@example.com",
    "bob@example.com",
    "carol@x",
  ]);
  assert.equal(formatListInput(["a", "b"]), "a, b");
  assert.equal(formatListInput(undefined), "");
});

test("label selectors parse key=value pairs and ignore malformed tokens", () => {
  assert.deepEqual(parseLabelSelectorInput("org=payments, tier=1, =bad, plain"), {
    org: "payments",
    tier: "1",
  });
  assert.equal(
    formatLabelSelectorInput({ org: "payments", tier: "1" }),
    "org=payments, tier=1",
  );
});

test("rule summaries describe unconstrained dimensions", () => {
  assert.equal(
    summarizeRuleSubjects({ id: "r", actions: ["agent.view"] }),
    "everyone",
  );
  assert.equal(
    summarizeRuleSubjects({ id: "r", actions: [], groups: ["ops"], subjects: ["a@x"] }),
    "groups: ops · a@x",
  );
  assert.equal(
    summarizeRuleResources({ id: "r", actions: [] }),
    "all agents",
  );
  assert.equal(
    summarizeRuleResources({
      id: "r",
      actions: [],
      agents: ["identity:lead"],
      match_labels: { org: "payments" },
    }),
    "agents: identity:lead · labels: org=payments",
  );
});

test("rule drafts only serialize the dimensions the user constrained", () => {
  const draft = emptyRuleDraft();
  draft.id = " ops-view-all ";
  draft.groups = "ops";
  draft.actions = ["agent.view"];
  const rule = ruleFromDraft(draft);
  assert.deepEqual(rule, {
    id: "ops-view-all",
    effect: "allow",
    actions: ["agent.view"],
    groups: ["ops"],
  });

  draft.effect = "deny";
  draft.agents = "identity:secret";
  draft.matchLabels = "org=payments";
  const deny = ruleFromDraft(draft);
  assert.equal(deny.effect, "deny");
  assert.deepEqual(deny.agents, ["identity:secret"]);
  assert.deepEqual(deny.match_labels, { org: "payments" });
});

test("a rule without a description is an unnamed rule; its ID is never its name", () => {
  assert.equal(ruleTitle({ description: "Ops can see every agent" }), "Ops can see every agent");
  assert.equal(ruleTitle({}), "Unnamed rule");
  assert.equal(ruleTitle({ description: "   " }), "Unnamed rule");
  // The delete confirmation names the rule as people know it; the ID is
  // only the parenthetical that tells two rules apart.
  assert.equal(
    ruleDeleteConfirmText({ id: "ops-view-all", description: "Ops can see every agent" }),
    'Delete the rule "Ops can see every agent" (ID ops-view-all)? Access it grants (or denies) stops immediately.',
  );
  assert.equal(
    ruleDeleteConfirmText({ id: "deny-lifecycle-outside-ops" }),
    "Delete this unnamed rule (ID deny-lifecycle-outside-ops)? Access it grants (or denies) stops immediately.",
  );
  assert.doesNotMatch(ruleDeleteConfirmText({ id: "deny-lifecycle-outside-ops" }), /^Delete rule "/);
});

test("permissions over team packages read as team packages, not mobpacks", () => {
  assert.equal(accessActionLabel("mobpack.author"), "Author team packages");
  assert.equal(accessActionLabel("mobpack.deploy"), "Deploy team packages");
  for (const action of ["mobpack.author", "mobpack.deploy"]) {
    assert.doesNotMatch(accessActionLabel(action), /mobpack/i, action);
  }
});

test("the tool grant permission reads in words and joins the agent family", () => {
  assert.equal(accessActionLabel("agent.tool_grants.manage"), "Grant tools to agents");
  assert.equal(isKnownAccessAction("agent.tool_grants.manage"), true);
  assert.equal(accessActionLabel("agent.tool_grants.*"), "All agent tool grant actions");
});

test("member_keyed: a rule that lists mobs keeps them through the editor's draft", () => {
  const stored = {
    id: "harbor-desks",
    effect: "allow" as const,
    groups: ["ops"],
    actions: ["agent.view"],
    agents: ["billing"],
    mobs: ["harbor", "quay"],
  };
  const draft = draftFromRule(stored);
  draft.description = "Ops see the harbor desks";
  draft.actions = ["agent.view", "agent.send"];
  assert.deepEqual(ruleFromDraft(draft), {
    ...stored,
    description: "Ops see the harbor desks",
    actions: ["agent.view", "agent.send"],
  });
  // Every mob stays every mob.
  assert.deepEqual(ruleFromDraft(draftFromRule({ id: "all", actions: ["agent.view"], mobs: ["*"] })).mobs, ["*"]);
  // The saved rule holds its own list, not the stored rule's array.
  assert.notEqual(ruleFromDraft(draftFromRule(stored)).mobs, stored.mobs);
});

test("member_keyed: a rule of the default mob is saved without mobs", () => {
  assert.equal("mobs" in ruleFromDraft(draftFromRule({ id: "desks", actions: ["agent.view"] })), false);
  assert.equal("mobs" in ruleFromDraft(draftFromRule({ id: "desks", actions: ["agent.view"], mobs: [] })), false);
  const fresh = emptyRuleDraft();
  fresh.id = "new";
  fresh.actions = ["agent.view"];
  assert.equal("mobs" in ruleFromDraft(fresh), false);
});

test("member_keyed: a rule summary names the teams the rule lists", () => {
  assert.equal(
    summarizeRuleResources({ id: "r", actions: ["agent.view"], agents: ["billing"], mobs: ["harbor", "quay"] }),
    "agents: billing · teams: harbor, quay",
  );
  assert.equal(summarizeRuleResources({ id: "r", actions: ["agent.view"], mobs: ["*"] }), "every team");
});

test("the permission to add single tools reads in words, beside the one a hand-back needs", () => {
  assert.equal(accessActionLabel("agent.tools.assign"), "Add single tools to agents");
  assert.equal(isKnownAccessAction("agent.tools.assign"), true);
  assert.equal(accessActionLabel("agent.tools.*"), "All agent tool actions");
  assert.equal(accessActionLabel("agent.tool_grants.manage"), "Grant tools to agents");
});

test("a rule's tools go through the editor as action entries: read from them, written as them, and never as a member of their own", () => {
  const ASSIGN = "agent.tools.assign";
  const unit = (tool: string) => `${ASSIGN}:${tool}`;
  // Load: the tools in the one list a person edits, and the permission they are of among the permissions, once.
  const stored = { id: "search", effect: "allow" as const, groups: ["ops"], actions: ["agent.view", unit("web_search"), unit("read_file")] };
  const draft = draftFromRule(stored);
  assert.equal(draft.units, "web_search, read_file");
  assert.deepEqual(draft.actions, ["agent.view", ASSIGN]);
  // Save: the same entries, where the permission stood, and no other member for them.
  assert.deepEqual(ruleFromDraft(draft), stored);
  assert.equal("units" in ruleFromDraft(draft), false);
  // What a person types is saved each once, in the order typed, and the permission without a tool is left out.
  draft.units = " apply_patch, web_search,, apply_patch \n read_file ";
  assert.deepEqual(ruleFromDraft(draft).actions, ["agent.view", unit("apply_patch"), unit("web_search"), unit("read_file")]);
  // No tool listed: the permission the person chose is kept as it is, and gives no tool.
  draft.units = " , ";
  assert.deepEqual(ruleFromDraft(draft).actions, ["agent.view", ASSIGN]);
  assert.equal("units" in ruleFromDraft(draft), false);
  assert.equal("units" in ruleFromDraft(draftFromRule({ id: "plain", actions: ["agent.view"] })), false);
  assert.deepEqual(ruleFromDraft(draftFromRule({ id: "plain", actions: ["agent.view"] })).actions, ["agent.view"]);
  assert.equal(emptyRuleDraft().units, "");
  // A member for tools beside the actions, as an older shape wrote it, is not read and not written back.
  const older = { id: "older", effect: "allow", actions: [ASSIGN], units: ["web_search"] } as Parameters<typeof draftFromRule>[0];
  assert.equal(draftFromRule(older).units, "");
  assert.deepEqual(ruleFromDraft(draftFromRule(older)), { id: "older", effect: "allow", actions: [ASSIGN] });
  // An allow rule stored with the permission beside its tools: the permission gives nothing, and is not written again.
  const beside = draftFromRule({ id: "beside", effect: "allow", actions: [ASSIGN, unit("web_search"), unit("web_search")] });
  assert.deepEqual(beside.actions, [ASSIGN]);
  assert.equal(beside.units, "web_search");
  assert.deepEqual(ruleFromDraft(beside).actions, [unit("web_search")]);
  // A pattern stays an entry of its own, beside the tools.
  const pattern = { id: "agents", effect: "allow" as const, actions: ["agent.*", unit("web_search")] };
  assert.deepEqual(draftFromRule(pattern).actions, ["agent.*", ASSIGN]);
  assert.deepEqual(ruleFromDraft(draftFromRule(pattern)), pattern);
  // A new rule: the person chooses the permission and lists tools.
  const fresh = emptyRuleDraft();
  fresh.id = "new";
  fresh.actions = [ASSIGN, "agent.view"];
  fresh.units = "web_search, read_file";
  assert.deepEqual(ruleFromDraft(fresh), { id: "new", effect: "allow", actions: [unit("web_search"), unit("read_file"), "agent.view"] });
  // No draft holds a tool among its permissions, and no save writes one twice.
  for (const rule of [stored, pattern, { id: "twice", actions: [unit("a"), unit("b"), unit("a"), ASSIGN] }]) {
    const loaded = draftFromRule(rule);
    assert.deepEqual(loaded.actions.filter((entry) => entry.startsWith(`${ASSIGN}:`)), [], rule.id);
    const saved = ruleFromDraft(loaded).actions;
    assert.equal(new Set(saved).size, saved.length, rule.id);
  }
});

test("a deny rule's tools go through the editor without a change of what it denies", () => {
  const ASSIGN = "agent.tools.assign";
  const unit = (tool: string) => `${ASSIGN}:${tool}`;
  // A deny that only lists tools denies those: read and written as it is.
  const some = { id: "no-search", effect: "deny" as const, actions: [unit("web_search"), unit("read_file")] };
  assert.equal(draftFromRule(some).units, "web_search, read_file");
  assert.deepEqual(ruleFromDraft(draftFromRule(some)), some);
  // A deny that names the permission without a tool denies every tool: kept as it is.
  const all = { id: "no-tools", effect: "deny" as const, actions: [ASSIGN] };
  assert.equal(draftFromRule(all).units, "");
  assert.deepEqual(ruleFromDraft(draftFromRule(all)), all);
  // One stored with both denies every tool. It is held as that, a deny that lists no tool: a save that changed
  // nothing must not narrow it to the tools listed.
  const both = draftFromRule({ id: "both", effect: "deny", actions: [unit("web_search"), ASSIGN] });
  assert.equal(both.units, "");
  assert.deepEqual(both.actions, [ASSIGN]);
  assert.deepEqual(ruleFromDraft(both).actions, [ASSIGN]);
  // A person who lists tools in a deny rule denies those, and not every tool.
  both.units = "web_search";
  assert.deepEqual(ruleFromDraft(both).actions, [unit("web_search")]);
  // A pattern that covers the permission stays beside the tools, as stored: such a rule denies every tool.
  const pattern = { id: "no-agent-actions", effect: "deny" as const, actions: ["agent.*", unit("web_search")] };
  assert.equal(draftFromRule(pattern).units, "web_search");
  assert.deepEqual(ruleFromDraft(draftFromRule(pattern)), pattern);
});

test("a rule for adding single tools says what its entries give: none listed gives no tool, a deny without a tool denies every tool", () => {
  const ASSIGN = "agent.tools.assign";
  const unit = (tool: string) => `${ASSIGN}:${tool}`;
  assert.equal(ruleUnitsWords({ effect: "allow", actions: [unit("web_search"), unit("read_file")] }), "Gives web_search, read_file to add.");
  assert.equal(ruleUnitsWords({ effect: "allow", actions: [ASSIGN, unit("web_search")] }), "Gives web_search to add.");
  assert.equal(ruleUnitsWords({ effect: "allow", actions: [ASSIGN] }), "Lists no tool: it gives no tool to add.");
  assert.equal(ruleUnitsWords({ actions: ["*"] }), "Lists no tool: it gives no tool to add.");
  assert.equal(ruleUnitsWords({ effect: "deny", actions: [ASSIGN] }), "Lists no tool: it denies adding every tool.");
  assert.equal(ruleUnitsWords({ effect: "deny", actions: ["agent.tools.*"] }), "Lists no tool: it denies adding every tool.");
  assert.equal(ruleUnitsWords({ effect: "deny", actions: [unit("web_search")] }), "Denies adding web_search.");
  // A deny that lists tools and also names the permission without a tool, by name or by a pattern: every tool.
  for (const entry of [ASSIGN, "*", "agent.*", "agent.tools.*"]) {
    assert.equal(
      ruleUnitsWords({ effect: "deny", actions: [unit("web_search"), unit("read_file"), entry] }),
      "Denies adding every tool, not only web_search, read_file: it also covers the permission without a tool.",
      entry,
    );
  }
  assert.equal(ruleUnitsHint("allow"), "Tool names, separated by commas. An allow rule gives only the tools it lists: with none listed it gives no tool.");
  assert.equal(ruleUnitsHint("deny"), "Tool names, separated by commas. A deny rule that lists no tool denies adding every tool.");
});

test("the access screen says that adding a tool needs both the tool and the grant permission on the agent, and a hand-back only that permission", () => {
  assert.equal(
    TOOL_HAND_BACK_NOTE,
    'Adding a tool needs the tool listed in an allow rule here and "Grant tools to agents" on the agent. Handing an added tool back needs only "Grant tools to agents", and no tool.',
  );
  // The permission is said by its label, whatever the label is.
  assert.equal(TOOL_HAND_BACK_NOTE.split(`"${accessActionLabel(TOOL_HAND_BACK_ACTION)}"`).length - 1, 2);
});
