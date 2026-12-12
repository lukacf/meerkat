// The Access panel's model (spec B13): who can do what, computed from the
// access rules the way the owner evaluates them, and how the rules overlap.
// Pure functions over the access configuration, tested without React. The
// owner stays the authority: the panel checks a cell with
// `meta/access/preview` before calling it verified.

import { TOOLS_ASSIGN_ACTION, toolsAssignEntryTool } from "../lib/access-actions";
import type { ConsoleAccessConfig, ConsoleAccessRule } from "../types";

/** A column of the matrix: a family of permissions people think of as one. */
export interface AccessFamily {
  id: string;
  label: string;
  actions: readonly string[];
}

/** The families, in the matrix's order. A permission the owner lists that no
 * family names lands in "Other". */
export const ACCESS_FAMILIES: readonly AccessFamily[] = [
  { id: "view", label: "View", actions: ["agent.view", "topology.view", "topology.audit", "mob.observe"] },
  { id: "message", label: "Message", actions: ["agent.send", "schedule.manage"] },
  {
    id: "lifecycle",
    label: "Lifecycle",
    actions: [
      "agent.spawn", "agent.respawn", "agent.retire", "agent.reset",
      "agent.identity.create", "agent.identity.manage", "agent.identity.remove",
    ],
  },
  { id: "tools", label: "Tools", actions: ["agent.tool_grants.manage", TOOLS_ASSIGN_ACTION] },
  {
    id: "approvals",
    label: "Approvals",
    actions: ["gating.view", "gating.decide", "decisions.view", "decisions.decide", "decisions.admin"],
  },
  {
    id: "memory",
    label: "Memory",
    actions: [
      "agent.memory.read", "agent.memory.write", "agent.memory.delete", "agent.memory.admin",
      "operator.memory.read", "operator.memory.read_any", "mob.memory.read", "mob.memory.propose",
      "mob.memory.commit", "mob.memory.delete",
      "memory.quarantine.review",
    ],
  },
  { id: "workgraph", label: "WorkGraph", actions: ["workgraph.view", "workgraph.manage"] },
  {
    id: "routing",
    label: "Routing",
    actions: ["runtime.admin", "topology.connect", "topology.disconnect", "topology.reconnect", "topology.bulk", "topology.cross_authority"],
  },
  {
    id: "admin",
    label: "Admin",
    actions: ["access.admin", "audit.view", "mobpack.author", "mobpack.deploy", "extension.read", "extension.edit", "extension.manage"],
  },
];

/** The families with the owner's own permission list: each keeps the
 * permissions the owner lists, an empty family drops out, and permissions
 * no family names form "Other". */
export function familiesFor(catalog: readonly string[]): AccessFamily[] {
  const known = new Set(ACCESS_FAMILIES.flatMap((family) => family.actions));
  const listed = new Set(catalog);
  const families = ACCESS_FAMILIES
    .map((family) => ({ ...family, actions: family.actions.filter((action) => listed.has(action)) }))
    .filter((family) => family.actions.length > 0);
  const other = catalog.filter((action) => !known.has(action));
  if (other.length) families.push({ id: "other", label: "Other", actions: other });
  return families;
}

/** A row of the matrix: everyone with admin, a group, a person a rule names,
 * or anyone at all. */
export interface AccessPrincipal {
  id: string;
  kind: "admins" | "group" | "person" | "everyone";
  label: string;
  /** The person (a person row). */
  subject?: string;
  /** Groups the row's people belong to. */
  groups: readonly string[];
  /** Signed in: rules for "*" (any signed-in person) apply. */
  signedIn: boolean;
}

export type CellState = "all" | "some" | "none" | "denied";

/** How one permission comes out for one row. */
export interface ActionVerdict {
  action: string;
  state: CellState;
  /** The rule that decides it: the deny that wins, else the allow. */
  rule?: ConsoleAccessRule;
  /** Deny rules that cut an allow down to some agents. */
  except?: readonly ConsoleAccessRule[];
  /** For the permission to add single tools: the tools the allow rules
   * list, without the ones a deny rule lists for every agent. A rule gives
   * the tools it lists and no other, so this permission is never "all" for
   * anyone but an admin. */
  units?: readonly string[];
}

/** The tools a rule lists, each once: the text after the colon of its
 * action entries of the form `agent.tools.assign:<tool name>`, as it
 * stands. An entry with nothing after the colon lists none. */
export function ruleUnits(rule: Pick<ConsoleAccessRule, "actions">): string[] {
  const units = rule.actions.map(toolsAssignEntryTool).filter((unit): unit is string => unit !== null);
  return [...new Set(units)];
}

/** Whether a rule names the permission to add single tools without a
 * tool: by its name, or by a pattern that matches it ("*", "agent.*",
 * "agent.tools.*"). Such an entry names no tool: an allow rule gives none
 * by it, and a deny rule denies every tool by it, also where it lists
 * tools beside it. */
export function ruleNamesToolsAssign(rule: Pick<ConsoleAccessRule, "actions">): boolean {
  return rule.actions.some((pattern) => actionPatternMatches(pattern, TOOLS_ASSIGN_ACTION));
}

/** Whether a rule is one that says something of adding single tools: it
 * names that permission, by name or by a pattern, or lists a tool. */
export function ruleAssignsTools(rule: Pick<ConsoleAccessRule, "actions">): boolean {
  return ruleNamesToolsAssign(rule) || ruleUnits(rule).length > 0;
}

/** Whether a rule is about `action`: an entry of it matches the action,
 * or, for adding single tools, the rule lists a tool. A rule that only
 * lists tools is a rule about that permission. */
function ruleMatchesAction(rule: Pick<ConsoleAccessRule, "actions">, action: string): boolean {
  if (rule.actions.some((pattern) => actionPatternMatches(pattern, action))) return true;
  return action === TOOLS_ASSIGN_ACTION && ruleUnits(rule).length > 0;
}

/** The permissions and patterns a rule names, as its entries stand, with
 * the tools it lists read as the one permission they are of: its key, once,
 * where the first of them (or the key itself) stands. What a card and the
 * editor show of a rule's entries: a tool is never shown as a permission. */
export function rulePermissions(rule: Pick<ConsoleAccessRule, "actions">): string[] {
  const permissions: string[] = [];
  for (const entry of rule.actions) {
    const permission = toolsAssignEntryTool(entry) === null ? entry : TOOLS_ASSIGN_ACTION;
    if (permission === TOOLS_ASSIGN_ACTION && permissions.includes(permission)) continue;
    permissions.push(permission);
  }
  return permissions;
}

/** Whether an allow rule gives nothing of a permission: only the rule for
 * adding single tools that lists no tool. A deny rule always denies: one
 * that names the permission without a tool denies every tool. */
function allowGivesNothing(rule: ConsoleAccessRule, action: string): boolean {
  return action === TOOLS_ASSIGN_ACTION && rule.effect !== "deny" && ruleUnits(rule).length === 0;
}

export interface CellVerdict {
  state: CellState;
  actions: readonly ActionVerdict[];
}

/** Whether an action pattern ("*", "agent.*", an exact name) matches an
 * action, as the owner matches them. */
export function actionPatternMatches(pattern: string, action: string): boolean {
  if (pattern === "*" || pattern === action) return true;
  if (!pattern.endsWith(".*")) return false;
  const prefix = pattern.slice(0, -2);
  return action.startsWith(`${prefix}.`);
}

/** Whether a pattern is one the owner accepts against its permission list:
 * "*", a "prefix.*" that matches a listed permission, a listed name, or an
 * entry about one tool (`agent.tools.assign:<tool name>`) where the list
 * holds the permission to add single tools. The owner takes any text after
 * the colon; an entry of that form with nothing after it is none. */
export function actionPatternIsKnown(pattern: string, catalog: readonly string[]): boolean {
  if (pattern === "*") return true;
  if (toolsAssignEntryTool(pattern) !== null) return catalog.includes(TOOLS_ASSIGN_ACTION);
  if (pattern.endsWith(".*")) return catalog.some((action) => actionPatternMatches(pattern, action));
  return catalog.includes(pattern);
}

export function hasResourceSelector(rule: ConsoleAccessRule): boolean {
  return Boolean(rule.agents?.length || rule.roles?.length || Object.keys(rule.match_labels ?? {}).length || rule.mobs?.length);
}

function mentionsMemory(pattern: string): boolean {
  const base = pattern.endsWith(".*") ? pattern.slice(0, -2) : pattern;
  return base.split(".").includes("memory");
}

/** The rules as the owner evaluates them: a configuration that names no
 * memory permission anywhere lets every rule that covers agent.view also
 * cover agent.memory.read ("read rides view", the owner's compatibility for
 * configurations older than the memory permissions). */
export function effectiveRules(rules: readonly ConsoleAccessRule[]): ConsoleAccessRule[] {
  const naive = !rules.some((rule) => rule.actions.some(mentionsMemory));
  if (!naive) return [...rules];
  return rules.map((rule) => {
    const view = rule.actions.some((pattern) => actionPatternMatches(pattern, "agent.view"));
    const read = rule.actions.some((pattern) => actionPatternMatches(pattern, "agent.memory.read"));
    return view && !read ? { ...rule, actions: [...rule.actions, "agent.memory.read"] } : rule;
  });
}

/** Whether a rule applies to a row's people: a rule naming no one applies to
 * everyone; "*" to anyone signed in; else the named people and groups. */
export function ruleApplies(rule: ConsoleAccessRule, principal: AccessPrincipal): boolean {
  const subjects = rule.subjects ?? [];
  const groups = rule.groups ?? [];
  if (subjects.length === 0 && groups.length === 0) return true;
  if (principal.signedIn && subjects.includes("*")) return true;
  if (principal.subject && subjects.includes(principal.subject)) return true;
  return groups.some((group) => principal.groups.includes(group));
}

export function actionVerdict(rules: readonly ConsoleAccessRule[], principal: AccessPrincipal, action: string): ActionVerdict {
  if (principal.kind === "admins") return { action, state: "all" };
  const matching = rules.filter((rule) => ruleApplies(rule, principal) && ruleMatchesAction(rule, action));
  if (action === TOOLS_ASSIGN_ACTION) return assignVerdict(matching);
  const denies = matching.filter((rule) => rule.effect === "deny");
  const allows = matching.filter((rule) => rule.effect !== "deny");
  const wholeDeny = denies.find((rule) => !hasResourceSelector(rule));
  if (wholeDeny) return { action, state: "denied", rule: wholeDeny };
  const wholeAllow = allows.find((rule) => !hasResourceSelector(rule));
  if (wholeAllow) return denies.length ? { action, state: "some", rule: wholeAllow, except: denies } : { action, state: "all", rule: wholeAllow };
  if (allows.length) return { action, state: "some", rule: allows[0], except: denies.length ? denies : undefined };
  return { action, state: "none" };
}

/**
 * How adding single tools comes out for the rules that apply to a row and
 * are about that permission. A rule is about the tools it lists (its
 * entries `agent.tools.assign:<tool name>`); the permission without a
 * tool, by name or by a pattern, names none. So an allow rule that lists
 * no tool gives no tool, and a deny rule that names the permission without
 * a tool denies every tool, whatever it lists beside it. A deny for every
 * agent that does so denies it whole; otherwise the tools the allow rules
 * list are given, without the ones a deny for every agent lists, and that
 * is never more than "some": no rule gives every tool. A deny on some
 * agents only, or of some of the tools, is an exception.
 */
function assignVerdict(matching: readonly ConsoleAccessRule[]): ActionVerdict {
  const action = TOOLS_ASSIGN_ACTION;
  const denies = matching.filter((rule) => rule.effect === "deny");
  const allows = matching.filter((rule) => rule.effect !== "deny" && !allowGivesNothing(rule, action));
  const wholeDeny = denies.find((rule) => !hasResourceSelector(rule) && ruleNamesToolsAssign(rule));
  if (wholeDeny) return { action, state: "denied", rule: wholeDeny };
  const deniedEverywhere = new Set(denies.filter((rule) => !hasResourceSelector(rule)).flatMap(ruleUnits));
  const units = [...new Set(allows.flatMap(ruleUnits))].filter((unit) => !deniedEverywhere.has(unit)).sort();
  if (units.length === 0) {
    // Every tool an allow lists is denied again, for every agent.
    const deny = denies.find((rule) => !hasResourceSelector(rule));
    return allows.length && deny ? { action, state: "denied", rule: deny } : { action, state: "none" };
  }
  const rule = allows.find((allow) => !hasResourceSelector(allow)) ?? allows[0];
  return { action, state: "some", rule, units, ...(denies.length ? { except: denies } : {}) };
}

/** One cell: every permission of the family allowed on every agent (all),
 * none allowed and at least one denied by a rule (denied), none allowed
 * (none), else partly (some agents, or some of the permissions). */
export function cellVerdict(rules: readonly ConsoleAccessRule[], principal: AccessPrincipal, family: AccessFamily): CellVerdict {
  const actions = family.actions.map((action) => actionVerdict(rules, principal, action));
  const states = new Set(actions.map((verdict) => verdict.state));
  let state: CellState;
  if (actions.length && actions.every((verdict) => verdict.state === "all")) state = "all";
  else if (actions.every((verdict) => verdict.state === "none" || verdict.state === "denied")) state = states.has("denied") ? "denied" : "none";
  else state = "some";
  return { state, actions };
}

/** The rows: admins, each group, each person a rule names (by name, not
 * "*"), then everyone. */
export function matrixRows(config: ConsoleAccessConfig): AccessPrincipal[] {
  const groups = Object.entries(config.groups ?? {});
  const rows: AccessPrincipal[] = [{ id: "admins", kind: "admins", label: "Admins", groups: [], signedIn: true }];
  for (const [name] of groups) rows.push({ id: `group:${name}`, kind: "group", label: name, groups: [name], signedIn: true });
  const named = new Set<string>();
  for (const rule of config.rules ?? []) for (const subject of rule.subjects ?? []) if (subject && subject !== "*") named.add(subject);
  // Index only the named rows. Retain configuration order and one
  // membership per group, even when a list repeats the same person.
  const memberships = new Map<string, string[]>();
  for (const [name, group] of groups) {
    for (const subject of new Set(group.members ?? [])) {
      if (!named.has(subject)) continue;
      const memberOf = memberships.get(subject) ?? [];
      memberOf.push(name);
      memberships.set(subject, memberOf);
    }
  }
  for (const subject of [...named].sort()) {
    rows.push({ id: `person:${subject}`, kind: "person", label: subject, subject, groups: memberships.get(subject) ?? [], signedIn: true });
  }
  rows.push({ id: "everyone", kind: "everyone", label: "Everyone", groups: [], signedIn: false });
  return rows;
}

/** Who a row's check runs as: the first admin, a member of the group, the
 * person, or (everyone) no one signed in. Null when there is nobody to run
 * it as (a group without members, no admin). */
export function checkSubject(principal: AccessPrincipal, config: ConsoleAccessConfig): { subject: string | null; note: string } | null {
  if (principal.kind === "admins") {
    const admin = (config.admins ?? []).find((value) => value.trim());
    return admin ? { subject: admin, note: `Checked as ${admin}, an admin.` } : null;
  }
  if (principal.kind === "group") {
    const name = principal.groups[0];
    const member = (config.groups?.[name]?.members ?? []).find((value) => value.trim());
    return member ? { subject: member, note: `Checked as ${member}, a member of ${name}.` } : null;
  }
  if (principal.kind === "person" && principal.subject) return { subject: principal.subject, note: `Checked as ${principal.subject}.` };
  return { subject: null, note: "Checked as someone who is not signed in." };
}

/** How the deny rules cut into an allow rule: the permissions of the allow
 * rule a deny takes away for the same people and agents, by deny rule. */
export interface RuleOverlap {
  rule: ConsoleAccessRule;
  actions: readonly string[];
}

export interface RuleCoverage {
  /** Every permission the rule grants is denied again. */
  shadowed: boolean;
  /** Deny rules that take some of an allow rule's permissions away. */
  deniedBy: readonly RuleOverlap[];
  /** Allow rules a deny rule cuts into. */
  overrides: readonly RuleOverlap[];
}

function covers<T>(outer: readonly T[] | undefined, inner: readonly T[] | undefined): boolean {
  if (!outer || outer.length === 0) return true;
  if (!inner || inner.length === 0) return false;
  return inner.every((value) => outer.includes(value));
}

/** Whether a deny rule reaches every mob an allow rule does, as the owner
 * reads `mobs`: a deny that lists none holds in every mob, "*" is every
 * mob, and an allow that lists none is the default mob's. The default
 * mob's id is not known here, so a deny that lists mobs is never taken to
 * reach an allow of the default mob. */
function denyCoversMobs(deny: ConsoleAccessRule, allow: ConsoleAccessRule): boolean {
  const denied = deny.mobs ?? [];
  if (denied.length === 0 || denied.includes("*")) return true;
  const allowed = allow.mobs ?? [];
  if (allowed.length === 0 || allowed.includes("*")) return false;
  return allowed.every((mob) => denied.includes(mob));
}

/** Whether a deny rule reaches everyone and everything an allow rule does. */
function denyCoversScope(deny: ConsoleAccessRule, allow: ConsoleAccessRule): boolean {
  const denyNamesNoOne = !(deny.subjects?.length) && !(deny.groups?.length);
  const allowNamesNoOne = !(allow.subjects?.length) && !(allow.groups?.length);
  let people: boolean;
  if (denyNamesNoOne) people = true;
  else if (allowNamesNoOne) people = false;
  else {
    const subjects = allow.subjects ?? [];
    const groups = allow.groups ?? [];
    people = groups.every((group) => (deny.groups ?? []).includes(group))
      && subjects.every((subject) => (deny.subjects ?? []).includes(subject) || ((deny.subjects ?? []).includes("*") && subject !== ""));
  }
  if (!people) return false;
  if (!denyCoversMobs(deny, allow)) return false;
  if (!hasResourceSelector(deny)) return true;
  const labels = (rule: ConsoleAccessRule) => Object.entries(rule.match_labels ?? {}).map(([key, value]) => `${key}=${value}`);
  return covers(deny.agents, allow.agents) && covers(deny.roles, allow.roles) && covers(labels(deny), labels(allow));
}

/** Whether a deny rule takes `action` away from an allow rule it reaches.
 * For adding single tools the two are about the tools they list: a deny
 * that names the permission without a tool takes every tool, and one that
 * only lists tools takes the permission only where it lists every tool the
 * allow gives. */
function denyTakes(deny: ConsoleAccessRule, allow: ConsoleAccessRule, action: string): boolean {
  if (action !== TOOLS_ASSIGN_ACTION) return true;
  if (ruleNamesToolsAssign(deny)) return true;
  const denied = ruleUnits(deny);
  return ruleUnits(allow).every((unit) => denied.includes(unit));
}

/** The permissions a rule is about, expanded against the owner's list. An
 * allow rule for adding single tools that lists no tool gives nothing of
 * it, and does not name it here; a rule that only lists tools does. */
export function ruleActions(rule: ConsoleAccessRule, catalog: readonly string[]): string[] {
  return catalog.filter((action) => ruleMatchesAction(rule, action) && !allowGivesNothing(rule, action));
}

export function ruleCoverage(rule: ConsoleAccessRule, rules: readonly ConsoleAccessRule[], catalog: readonly string[]): RuleCoverage {
  const own = ruleActions(rule, catalog);
  if (rule.effect === "deny") {
    const overrides = rules
      .filter((other) => other.id !== rule.id && other.effect !== "deny" && denyCoversScope(rule, other))
      .map((other) => ({ rule: other, actions: ruleActions(other, catalog).filter((action) => own.includes(action) && denyTakes(rule, other, action)) }))
      .filter((overlap) => overlap.actions.length > 0);
    return { shadowed: false, deniedBy: [], overrides };
  }
  const deniedBy = rules
    .filter((other) => other.id !== rule.id && other.effect === "deny" && denyCoversScope(other, rule))
    .map((other) => {
      // Expand a deny pattern against the catalog once per overlap.
      const denied = ruleActions(other, catalog);
      return { rule: other, actions: own.filter(action => denied.includes(action) && denyTakes(other, rule, action)) };
    })
    .filter((overlap) => overlap.actions.length > 0);
  const denied = new Set(deniedBy.flatMap((overlap) => overlap.actions));
  return { shadowed: own.length > 0 && own.every((action) => denied.has(action)), deniedBy, overrides: [] };
}

/** The approver identities the configuration names and who holds them. */
export interface AccessApprover {
  id: string;
  subjects: string[];
  groups: string[];
}

/** The configuration's approvers (read only in this console). */
export function accessApprovers(config: ConsoleAccessConfig | null | undefined): AccessApprover[] {
  const raw = (config as { approvers?: unknown } | null | undefined)?.approvers;
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return [];
  const strings = (value: unknown) => (Array.isArray(value) ? value.filter((item): item is string => typeof item === "string" && item.trim() !== "") : []);
  return Object.entries(raw as Record<string, unknown>)
    .map(([id, holders]) => {
      const record = holders && typeof holders === "object" ? holders as { subjects?: unknown; groups?: unknown } : {};
      return { id, subjects: strings(record.subjects), groups: strings(record.groups) };
    })
    .sort((a, b) => a.id.localeCompare(b.id));
}
