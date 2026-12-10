import { describe, expect, it } from "vitest";

import type { ConsoleAccessConfig, ConsoleAccessRule } from "../types";
import {
  accessApprovers,
  actionPatternIsKnown,
  actionPatternMatches,
  cellVerdict,
  checkSubject,
  effectiveRules,
  familiesFor,
  actionVerdict,
  hasResourceSelector,
  matrixRows,
  ruleActions,
  ruleAssignsTools,
  ruleCoverage,
  ruleNamesToolsAssign,
  rulePermissions,
  ruleUnits,
  type AccessPrincipal,
} from "./access-model";

const CATALOG = [
  "agent.view", "agent.send", "agent.memory.read", "agent.memory.write", "mob.memory.read",
  "agent.spawn", "gating.view", "gating.decide", "workgraph.manage", "runtime.admin",
  "access.admin", "mobpack.author", "mobpack.deploy",
];

/** The seeded preview's configuration: everyone may operate, deploys are
 * denied, leads decide approvals, contractors reach five desks and never
 * read memory. */
const seeded: ConsoleAccessConfig = {
  enabled: true,
  admins: ["ops-lead@example.com"],
  groups: {
    contractors: { members: ["temp1@example.com", "temp2@example.com"] },
    "support-leads": { members: ["ana.lima@example.com"] },
  },
  rules: [
    { id: "console-operators", effect: "allow", actions: ["*"], description: "Anyone may operate the team" },
    { id: "no-host-deploys", effect: "deny", actions: ["mobpack.deploy"], description: "Deploys run only from the pipeline" },
    { id: "leads-decide-approvals", effect: "allow", groups: ["support-leads"], actions: ["gating.view", "gating.decide", "workgraph.manage"] },
    { id: "contractors-domain-desks", effect: "allow", groups: ["contractors"], actions: ["agent.view", "agent.send", "agent.memory.read"], agents: ["billing", "shipping"] },
    { id: "contractors-no-memory", effect: "deny", groups: ["contractors"], actions: ["agent.memory.read", "mob.memory.read"] },
  ],
};

function family(id: string) {
  const found = familiesFor(CATALOG).find((candidate) => candidate.id === id);
  if (!found) throw new Error(`no family ${id}`);
  return found;
}

describe("access patterns", () => {
  it("match as the owner matches them and are known only against its list", () => {
    expect(actionPatternMatches("*", "agent.view")).toBe(true);
    expect(actionPatternMatches("agent.*", "agent.memory.read")).toBe(true);
    expect(actionPatternMatches("agent.*", "agentx.view")).toBe(false);
    expect(actionPatternMatches("agent.view", "agent.view")).toBe(true);
    expect(actionPatternIsKnown("*", CATALOG)).toBe(true);
    expect(actionPatternIsKnown("gating.*", CATALOG)).toBe(true);
    expect(actionPatternIsKnown("billing.*", CATALOG)).toBe(false);
    expect(actionPatternIsKnown("custom.old.action", CATALOG)).toBe(false);
  });

  it("let read ride view in a configuration that names no memory permission", () => {
    const naive: ConsoleAccessRule[] = [{ id: "view", effect: "allow", actions: ["agent.view"] }];
    expect(effectiveRules(naive)[0].actions).toEqual(["agent.view", "agent.memory.read"]);
    expect(effectiveRules(seeded.rules ?? [])[3].actions).toEqual(["agent.view", "agent.send", "agent.memory.read"]);
  });
});

describe("the access matrix", () => {
  const rules = effectiveRules(seeded.rules ?? []);
  const rows = matrixRows(seeded);
  const row = (id: string) => rows.find((candidate) => candidate.id === id)!;

  it("has admins, each group, each named person and everyone", () => {
    expect(rows.map((candidate) => candidate.id)).toEqual(["admins", "group:contractors", "group:support-leads", "everyone"]);
    expect(familiesFor(CATALOG).map((candidate) => candidate.id)).toEqual(["view", "message", "lifecycle", "approvals", "memory", "workgraph", "routing", "admin"]);
    expect(familiesFor([...CATALOG, "custom.new.action"]).at(-1)?.id).toBe("other");
  });

  it("marks what the rules decide: deny beats allow, selectors make some agents", () => {
    expect(cellVerdict(rules, row("admins"), family("admin")).state).toBe("all");
    // Everyone may do everything but deploy.
    expect(cellVerdict(rules, row("everyone"), family("view")).state).toBe("all");
    const admin = cellVerdict(rules, row("everyone"), family("admin"));
    expect(admin.state).toBe("some");
    expect(admin.actions.find((action) => action.action === "mobpack.deploy")?.state).toBe("denied");
    expect(admin.actions.find((action) => action.action === "mobpack.deploy")?.rule?.id).toBe("no-host-deploys");
    // Contractors read no memory: the deny wins over both allows.
    const memory = cellVerdict(rules, row("group:contractors"), family("memory"));
    expect(memory.actions.find((action) => action.action === "agent.memory.read")?.state).toBe("denied");
    expect(memory.actions.find((action) => action.action === "mob.memory.read")?.state).toBe("denied");
    expect(memory.state).toBe("some");
  });

  it("reads a configuration without the catch-all rule as the owner would", () => {
    const strict = { ...seeded, rules: (seeded.rules ?? []).filter((rule) => rule.id !== "console-operators") };
    const strictRules = effectiveRules(strict.rules ?? []);
    expect(cellVerdict(strictRules, row("group:contractors"), family("message")).state).toBe("some");
    expect(cellVerdict(strictRules, row("group:contractors"), family("memory")).state).toBe("denied");
    expect(cellVerdict(strictRules, row("group:contractors"), family("lifecycle")).state).toBe("none");
    expect(cellVerdict(strictRules, row("group:support-leads"), family("approvals")).state).toBe("all");
    expect(cellVerdict(strictRules, row("everyone"), family("approvals")).state).toBe("none");
  });

  it("checks a row as someone it stands for", () => {
    expect(checkSubject(row("admins"), seeded)).toEqual({ subject: "ops-lead@example.com", note: "Checked as ops-lead@example.com, an admin." });
    expect(checkSubject(row("group:contractors"), seeded)?.subject).toBe("temp1@example.com");
    expect(checkSubject(row("everyone"), seeded)?.subject).toBe(null);
    const empty = { ...seeded, groups: { empty: { members: [] } } };
    expect(checkSubject(matrixRows(empty).find((candidate) => candidate.id === "group:empty")!, empty)).toBe(null);
  });

  it("lists the people a rule names by name, in their groups", () => {
    const named = { ...seeded, rules: [...(seeded.rules ?? []), { id: "dana", effect: "deny" as const, subjects: ["temp2@example.com", "*"], actions: ["agent.spawn"] }] };
    const person = matrixRows(named).find((candidate) => candidate.id === "person:temp2@example.com");
    expect(person?.groups).toEqual(["contractors"]);
    expect(matrixRows(named).some((candidate) => candidate.id === "person:*")).toBe(false);
  });
});

describe("rule coverage", () => {
  it("names the deny rules that take permissions from an allow rule, and what a deny overrides", () => {
    const rules = seeded.rules ?? [];
    const operators = ruleCoverage(rules[0], rules, CATALOG);
    expect(operators.shadowed).toBe(false);
    expect(operators.deniedBy.map((overlap) => [overlap.rule.id, overlap.actions])).toEqual([["no-host-deploys", ["mobpack.deploy"]]]);
    const desks = ruleCoverage(rules[3], rules, CATALOG);
    expect(desks.deniedBy.map((overlap) => [overlap.rule.id, overlap.actions])).toEqual([["contractors-no-memory", ["agent.memory.read"]]]);
    const deny = ruleCoverage(rules[1], rules, CATALOG);
    expect(deny.overrides.map((overlap) => overlap.rule.id)).toEqual(["console-operators"]);
    const shadowed = ruleCoverage({ id: "deploy", effect: "allow", actions: ["mobpack.deploy"] }, [...rules, { id: "deploy", effect: "allow", actions: ["mobpack.deploy"] }], CATALOG);
    expect(shadowed.shadowed).toBe(true);
    // A deny for one group does not shadow a rule for everyone.
    expect(ruleCoverage(rules[0], [rules[0], rules[4]], CATALOG).deniedBy).toEqual([]);
  });
});

describe("approvers", () => {
  it("are read from the configuration, read only", () => {
    expect(accessApprovers({ ...seeded, approvers: { "role:release": { subjects: ["carol@example.com"], groups: ["support-leads"] } } } as ConsoleAccessConfig))
      .toEqual([{ id: "role:release", subjects: ["carol@example.com"], groups: ["support-leads"] }]);
    expect(accessApprovers(seeded)).toEqual([]);
  });
});

describe("member_keyed: rules that list mobs", () => {
  const everyone = { id: "everyone", kind: "everyone" as const, label: "Everyone", groups: [], signedIn: false };

  it("count the mobs as a selector: such a rule is no whole grant and no whole deny", () => {
    const harbor: ConsoleAccessRule = { id: "harbor", effect: "allow", actions: ["agent.view"], mobs: ["harbor"] };
    expect(hasResourceSelector(harbor)).toBe(true);
    expect(hasResourceSelector({ id: "plain", actions: ["agent.view"] })).toBe(false);
    expect(hasResourceSelector({ id: "plain", actions: ["agent.view"], mobs: [] })).toBe(false);
    const allowed = cellVerdict([harbor], everyone, { id: "one", label: "One", actions: ["agent.view"] });
    expect(allowed.state).toBe("some");
    const denied = cellVerdict(
      [{ id: "all", effect: "allow", actions: ["agent.view"] }, { ...harbor, id: "no-harbor", effect: "deny" }],
      everyone,
      { id: "one", label: "One", actions: ["agent.view"] },
    );
    expect(denied.state).toBe("some");
  });

  it("a deny that lists no mobs overrides in every mob, one that lists mobs only in those", () => {
    const allow = (id: string, mobs?: string[]): ConsoleAccessRule => ({ id, effect: "allow", actions: ["agent.view"], ...(mobs ? { mobs } : {}) });
    const deny = (id: string, mobs?: string[]): ConsoleAccessRule => ({ id, effect: "deny", actions: ["agent.view"], ...(mobs ? { mobs } : {}) });
    const allows = [allow("desks"), allow("harbor-desks", ["harbor"]), allow("quay-desks", ["quay"]), allow("every-desks", ["*"])];
    const overridden = (rule: ConsoleAccessRule) => ruleCoverage(rule, [...allows, rule], CATALOG).overrides.map((overlap) => overlap.rule.id);
    // A deny that lists no mobs holds in every mob, as the owner decides it.
    expect(overridden(deny("no-view"))).toEqual(["desks", "harbor-desks", "quay-desks", "every-desks"]);
    expect(overridden(deny("no-view-anywhere", ["*"]))).toEqual(["desks", "harbor-desks", "quay-desks", "every-desks"]);
    // A deny in listed mobs takes nothing from a rule of another mob, of
    // the default mob (whose id the Console does not know) or of every mob.
    expect(overridden(deny("no-harbor", ["harbor"]))).toEqual(["harbor-desks"]);
    expect(overridden(deny("no-ports", ["harbor", "quay"]))).toEqual(["harbor-desks", "quay-desks"]);
    expect(ruleCoverage(allows[0], [allows[0], deny("no-harbor", ["harbor"])], CATALOG).shadowed).toBe(false);
    expect(ruleCoverage(allows[1], [allows[1], deny("no-harbor", ["harbor"])], CATALOG).shadowed).toBe(true);
    expect(ruleCoverage(allows[1], [allows[1], deny("no-view")], CATALOG).shadowed).toBe(true);
  });
});

describe("adding single tools to an agent (agent.tools.assign): a rule is about the tools its action entries name", () => {
  const ASSIGN = "agent.tools.assign";
  const MANAGE = "agent.tool_grants.manage";
  const TOOLS_CATALOG = ["agent.view", MANAGE, ASSIGN];
  const everyone: AccessPrincipal = { id: "everyone", kind: "everyone", label: "Everyone", groups: [], signedIn: false };
  const admins: AccessPrincipal = { id: "admins", kind: "admins", label: "Admins", groups: [], signedIn: true };
  /** The action entry that is about one tool. */
  const unit = (tool: string) => `${ASSIGN}:${tool}`;
  /** A rule that lists `tools`, each as an entry of its own; with none, the rule names the permission without a tool. */
  const actionsOf = (tools: string[]) => (tools.length ? tools.map(unit) : [ASSIGN]);
  const allow = (id: string, tools: string[] = [], more: Partial<ConsoleAccessRule> = {}): ConsoleAccessRule => ({ id, effect: "allow", actions: actionsOf(tools), ...more });
  const deny = (id: string, tools: string[] = [], more: Partial<ConsoleAccessRule> = {}): ConsoleAccessRule => ({ id, effect: "deny", actions: actionsOf(tools), ...more });
  const verdict = (rules: ConsoleAccessRule[], principal = everyone) => actionVerdict(rules, principal, ASSIGN);
  /** The patterns that match the permission, and its own name: none of them names a tool. */
  const WITHOUT_A_TOOL = [ASSIGN, "*", "agent.*", "agent.tools.*"];

  it("joins the Tools family beside the permission a hand-back needs", () => {
    const tools = familiesFor(TOOLS_CATALOG).find((family) => family.id === "tools");
    expect(tools?.actions).toEqual([MANAGE, ASSIGN]);
    // A runtime that does not list it has no column entry for it.
    expect(familiesFor(["agent.view", MANAGE]).find((family) => family.id === "tools")?.actions).toEqual([MANAGE]);
  });

  it("reads the tools a rule lists from its action entries: the text after the colon as it stands, each once", () => {
    const rule = { actions: [unit("web_search"), unit("read_file"), unit("web_search"), "agent.view", unit("server:tool")] };
    expect(ruleUnits(rule)).toEqual(["web_search", "read_file", "server:tool"]);
    // The gateway compares the text after the colon with a tool's name as a whole. An entry with space around the
    // name is read as it stands: it is not the tool it resembles, and it is not that tool a second time.
    const padded = { actions: [unit("web_search"), `${ASSIGN}: web_search`, `${ASSIGN}:read_file `, `${ASSIGN}:   `] };
    expect(ruleUnits(padded)).toEqual(["web_search", " web_search", "read_file ", "   "]);
    expect(ruleUnits({ actions: [`${ASSIGN}: web_search`] })).not.toContain("web_search");
    // An entry with nothing after the colon lists none, and neither does the permission itself, a pattern, or another key.
    for (const entry of [`${ASSIGN}:`, ASSIGN, "*", "agent.tools.*", "agent.tools.assign.web_search", "agent.tools.assignweb_search", `x${unit("web_search")}`, "agent.view:web_search"]) {
      expect(ruleUnits({ actions: [entry] }), entry).toEqual([]);
    }
    expect(ruleUnits({ actions: [] })).toEqual([]);
    // The rule has no other member for tools: one written beside the actions is not read.
    const beside = { id: "old", actions: [ASSIGN], units: ["web_search"] } as ConsoleAccessRule;
    expect(ruleUnits(beside)).toEqual([]);
    expect(verdict([beside])).toEqual({ action: ASSIGN, state: "none" });
  });

  it("gives no tool by an allow rule that names the permission without a tool, by name or by a pattern", () => {
    for (const entry of WITHOUT_A_TOOL) {
      const rule = allow(`allow ${entry}`, [], { actions: [entry] });
      expect(verdict([rule]), entry).toEqual({ action: ASSIGN, state: "none" });
      expect(ruleNamesToolsAssign(rule), entry).toBe(true);
      expect(ruleAssignsTools(rule), entry).toBe(true);
      expect(ruleActions(rule, TOOLS_CATALOG), entry).not.toContain(ASSIGN);
      // Beside tools it still gives nothing of its own: only the tools listed.
      const beside = allow(`allow ${entry} beside`, [], { actions: [entry, unit("web_search")] });
      expect(verdict([beside]), entry).toEqual({ action: ASSIGN, state: "some", rule: beside, units: ["web_search"] });
    }
    // An entry that names no tool is no rule about the permission at all.
    const empty = allow("empty", [], { actions: [`${ASSIGN}:`] });
    expect(verdict([empty])).toEqual({ action: ASSIGN, state: "none" });
    expect(ruleAssignsTools(empty)).toBe(false);
    // The same pattern still gives every other permission it names.
    expect(actionVerdict([allow("star", [], { actions: ["*"] })], everyone, MANAGE).state).toBe("all");
    expect(ruleAssignsTools({ actions: ["agent.view"] })).toBe(false);
    expect(ruleNamesToolsAssign({ actions: [unit("web_search")] })).toBe(false);
  });

  it("is matched by a rule that only lists tools, wherever a rule is matched to the permission", () => {
    const search = allow("search", ["web_search", "read_file", "web_search"]);
    expect(search.actions).toEqual([unit("web_search"), unit("read_file"), unit("web_search")]);
    expect(ruleAssignsTools(search)).toBe(true);
    expect(ruleActions(search, TOOLS_CATALOG)).toEqual([ASSIGN]);
    expect(verdict([search])).toEqual({ action: ASSIGN, state: "some", rule: search, units: ["read_file", "web_search"] });
    expect(cellVerdict([search], everyone, { id: "tools", label: "Tools", actions: [ASSIGN] }).state).toBe("some");
    const only = deny("no-search", ["web_search"]);
    expect(ruleActions(only, TOOLS_CATALOG)).toEqual([ASSIGN]);
    expect(verdict([only])).toEqual({ action: ASSIGN, state: "none" });
    // And by no other permission: the entry is about adding that tool only.
    expect(actionVerdict([search], everyone, MANAGE)).toEqual({ action: MANAGE, state: "none" });
    expect(actionVerdict([search], everyone, "agent.view")).toEqual({ action: "agent.view", state: "none" });
    // A rule for other people is not matched, as ever.
    expect(verdict([allow("ops-search", ["web_search"], { groups: ["ops"] })])).toEqual({ action: ASSIGN, state: "none" });
  });

  it("gives the tools the allow rules list, and no other: never every tool", () => {
    const search = allow("search", ["web_search", "read_file"]);
    const more = allow("patch", ["apply_patch"], { agents: ["billing"] });
    expect(verdict([more, search])).toEqual({ action: ASSIGN, state: "some", rule: search, units: ["apply_patch", "read_file", "web_search"] });
    // An entry with space around the name gives the text it holds, which is no tool's name: not the tool it resembles.
    const padded: ConsoleAccessRule = { id: "padded", effect: "allow", actions: [`${ASSIGN}: web_search`] };
    expect(verdict([padded])).toEqual({ action: ASSIGN, state: "some", rule: padded, units: [" web_search"] });
    // Only an admin holds whatever the host makes available.
    expect(verdict([], admins)).toEqual({ action: ASSIGN, state: "all" });
  });

  it("denies every tool by a deny rule that names the permission without a tool, also where it lists tools beside it", () => {
    const search = allow("search", ["web_search", "read_file"]);
    for (const entry of WITHOUT_A_TOOL) {
      const all = deny(`deny ${entry}`, [], { actions: [entry] });
      expect(verdict([search, all]), entry).toEqual({ action: ASSIGN, state: "denied", rule: all });
      expect(verdict([all]), entry).toEqual({ action: ASSIGN, state: "denied", rule: all });
      // The tools it lists beside that entry change nothing: it still denies the tool it does not list.
      const beside = deny(`deny ${entry} beside`, [], { actions: [unit("web_search"), entry] });
      expect(ruleUnits(beside), entry).toEqual(["web_search"]);
      expect(verdict([search, beside]), entry).toEqual({ action: ASSIGN, state: "denied", rule: beside });
    }
  });

  it("denies only the tools a deny rule lists where it lists tools and nothing else", () => {
    const search = allow("search", ["web_search", "read_file"]);
    const one = deny("no-search", ["web_search"]);
    expect(verdict([search, one])).toEqual({ action: ASSIGN, state: "some", rule: search, units: ["read_file"], except: [one] });
    // Every tool the allow lists denied again: nothing is left.
    const both = deny("no-both", ["web_search", "read_file"]);
    expect(verdict([search, both])).toEqual({ action: ASSIGN, state: "denied", rule: both });
    // A deny on some agents only takes no tool away everywhere: an exception.
    const billing = deny("not-on-billing", [], { agents: ["billing"] });
    expect(verdict([search, billing])).toEqual({ action: ASSIGN, state: "some", rule: search, units: ["read_file", "web_search"], except: [billing] });
  });

  it("does not let the tools of one permission change another: a hand-back is its own permission, with no tool listed", () => {
    const manage: ConsoleAccessRule = { id: "hand-back", effect: "allow", actions: [MANAGE] };
    expect(actionVerdict([manage], everyone, MANAGE)).toEqual({ action: MANAGE, state: "all", rule: manage });
    // Adding is not given by it, and it is not given by a rule for adding.
    expect(verdict([manage])).toEqual({ action: ASSIGN, state: "none" });
    // A tool listed beside it gives the tool to add, and changes nothing of the hand-back.
    const both: ConsoleAccessRule = { ...manage, actions: [MANAGE, unit("web_search")] };
    expect(actionVerdict([both], everyone, MANAGE)).toEqual({ action: MANAGE, state: "all", rule: both });
    expect(verdict([both])).toEqual({ action: ASSIGN, state: "some", rule: both, units: ["web_search"] });
  });

  it("knows an entry about one tool where the runtime lists the permission, and none with nothing after the colon", () => {
    expect(actionPatternIsKnown(unit("web_search"), TOOLS_CATALOG)).toBe(true);
    expect(actionPatternIsKnown(ASSIGN, TOOLS_CATALOG)).toBe(true);
    // The owner takes any text after the colon, also one that is no tool's name.
    for (const entry of [`${ASSIGN}: web_search `, `${ASSIGN}:  `]) expect(actionPatternIsKnown(entry, TOOLS_CATALOG), entry).toBe(true);
    for (const entry of [`${ASSIGN}:`, "agent.tools.assign.web_search", "agent.view:web_search", `${MANAGE}:web_search`]) {
      expect(actionPatternIsKnown(entry, TOOLS_CATALOG), entry).toBe(false);
    }
    // A runtime that does not list the permission knows no entry of it.
    expect(actionPatternIsKnown(unit("web_search"), ["agent.view", MANAGE])).toBe(false);
    // The entry matches no permission as a pattern: it is read as a tool, by the rule.
    expect(actionPatternMatches(unit("web_search"), ASSIGN)).toBe(false);
  });

  it("names the permissions of a rule with the tools it lists read as the one permission they are of", () => {
    expect(rulePermissions({ actions: ["agent.view", unit("web_search"), unit("read_file"), MANAGE] })).toEqual(["agent.view", ASSIGN, MANAGE]);
    expect(rulePermissions({ actions: [unit("web_search"), ASSIGN] })).toEqual([ASSIGN]);
    expect(rulePermissions({ actions: [ASSIGN, unit("web_search")] })).toEqual([ASSIGN]);
    // Every other entry stands as it is, a pattern and an entry that names no tool included.
    expect(rulePermissions({ actions: ["*", "agent.*", `${ASSIGN}:`] })).toEqual(["*", "agent.*", `${ASSIGN}:`]);
    for (const actions of [[unit("web_search")], [ASSIGN, unit("a"), unit("b")], ["agent.*", unit("a")]]) {
      expect(rulePermissions({ actions }).filter((entry) => entry.startsWith(`${ASSIGN}:`)), actions.join()).toEqual([]);
    }
  });

  it("says how a deny cuts into an allow by the tools both list", () => {
    const search = allow("search", ["web_search", "read_file"]);
    const coverage = (rule: ConsoleAccessRule, others: ConsoleAccessRule[]) => ruleCoverage(rule, [rule, ...others], TOOLS_CATALOG);
    expect(coverage(search, [deny("no-tools")]).shadowed).toBe(true);
    expect(coverage(search, [deny("no-both", ["read_file", "web_search", "more"])]).shadowed).toBe(true);
    // A deny of one of the two tools does not take the permission away.
    expect(coverage(search, [deny("no-search", ["web_search"])])).toEqual({ shadowed: false, deniedBy: [], overrides: [] });
    // One that also names the permission without a tool takes every tool, whatever it lists.
    expect(coverage(search, [deny("no-search-and-all", [], { actions: [unit("web_search"), ASSIGN] })]).shadowed).toBe(true);
    expect(coverage(search, [deny("no-agent-actions", [], { actions: [unit("web_search"), "agent.*"] })]).shadowed).toBe(true);
    expect(coverage(deny("no-tools"), [search]).overrides.map((overlap) => overlap.rule.id)).toEqual(["search"]);
    expect(coverage(deny("no-search", ["web_search"]), [search]).overrides).toEqual([]);
    // An allow that lists no tool grants nothing of it, so nothing shadows it.
    expect(coverage(allow("bare"), [deny("no-tools")])).toEqual({ shadowed: false, deniedBy: [], overrides: [] });
  });
});
