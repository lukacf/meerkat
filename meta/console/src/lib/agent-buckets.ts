// The console's agent sections: the sections the sidebar's Category view
// lists agents in, the roster's groups and the topology's lanes. One rule,
// `agentSectionRule`, so every surface files an agent under the same words.
// Pure module (no React), so node test bundles can import it.
//
// The rule is for display only: nothing but those three views reads its
// answer, and it grants or refuses nothing.

import { compareDisplayNames } from "../../../packages/console-core/src/display-order";
import type { ConsoleAgentListConfig } from "../types";

/** The fields that file an agent: its group label, else its role or kind. */
export interface AgentBucketFields {
  group?: string | null;
  role?: string | null;
  kind?: string | null;
}

/** The fields the section rule reads: the bucket fields, display group,
 * labels and whatever a host's `agent_list.group_by` selectors name. */
export interface AgentSectionFields extends AgentBucketFields {
  labels?: Readonly<Record<string, string>> | null;
  presentation_group?: string | null;
  subgroup?: string | null;
  identity?: string | null;
  member_id?: string | null;
  agent_id?: string | null;
}

/** The buckets an agent is filed under when no configured group names it. */
export type AgentBucket = "Personal" | "Coordinators" | "Domains" | "Internal" | "Other";

/** The order the buckets are listed in when the configuration names none. */
export const AGENT_BUCKET_ORDER: readonly AgentBucket[] = ["Personal", "Coordinators", "Domains", "Internal", "Other"];

/** The bucket a group's words name, or null when they name none. */
function bucketNamedByGroup(group: string): AgentBucket | null {
  const g = group.toLowerCase();
  if (g.includes("coordinator")) return "Coordinators";
  if (g.includes("personal")) return "Personal";
  if (g.includes("internal")) return "Internal";
  if (g.includes("domain") || g.includes("responder") || g.includes("communication") || g.includes("specialist")) return "Domains";
  return null;
}

/** An agent's bucket when it has no explicit group: its group field (which
 * the gateway fills with the role when no group label is set), then its role
 * (or kind). */
export function bucketOf(a: AgentBucketFields): AgentBucket {
  const named = bucketNamedByGroup(a.group || "");
  if (named) return named;
  const p = (a.role || a.kind || "").toLowerCase();
  if (p.includes("coord") || p.includes("triage") || p.includes("router") || p.includes("commander")) return "Coordinators";
  if (p.includes("personal") || p.includes("identity") || p.includes("lead")) return "Personal";
  if (p.includes("gate") || p.includes("monitor") || p.includes("scribe")) return "Internal";
  return "Domains";
}

/** A host declaration wins over the display field, then the legacy label. */
export function explicitAgentGroup(agent: Pick<AgentSectionFields, "labels" | "presentation_group">): string | null {
  return agent.labels?.console_group?.trim() || agent.presentation_group?.trim() || agent.labels?.group?.trim() || null;
}

/** Group text for a single agent's details, independent of section selectors. */
export function displayAgentGroup(agent?: AgentSectionFields | null): string | null {
  return agent ? explicitAgentGroup(agent) || agent.group?.trim() || null : null;
}

/** The section an explicit group files an agent under: the bucket its words
 * name, else the group's own name. The role's words are never read. */
export function sectionOfExplicitGroup(group: string): string {
  const named = bucketNamedByGroup(group);
  if (named) return named;
  const lower = group.toLowerCase();
  return lower === "other" || lower === "others" ? "Other" : group;
}

/** The value one `agent_list.group_by` selector reads from an agent. */
export function agentSelectorValue(agent: AgentSectionFields, selector: string): string | null {
  const normalized = selector.trim();
  if (!normalized) return null;
  if (normalized.startsWith("labels.")) return agent.labels?.[normalized.slice("labels.".length)]?.trim() || null;
  if (normalized.startsWith("label:")) return agent.labels?.[normalized.slice("label:".length)]?.trim() || null;
  switch (normalized) {
    case "group": return agent.group?.trim() || null;
    case "subgroup": return agent.subgroup?.trim() || null;
    case "role": return agent.role?.trim() || null;
    case "kind": return agent.kind?.trim() || null;
    case "identity": return agent.identity?.trim() || null;
    case "member_id": return agent.member_id?.trim() || null;
    case "agent_id": return agent.agent_id?.trim() || null;
    default: return agent.labels?.[normalized]?.trim() || null;
  }
}

/** How the sidebar, the roster panel and the topology section their agents. */
export interface AgentSectionRule {
  /**
   * The section of an agent. `chain` is the agent's spawn chain from its root
   * to the agent itself (just the agent when it has no spawn parent): a
   * spawned agent is listed in the section its chain's root is listed in.
   */
  sectionOf(chain: readonly AgentSectionFields[]): string;
  /** A selector match on this member alone, before the root's fallback. */
  selectedGroup(agent: AgentSectionFields): string | null;
  /** The order the sections are listed in; sections it does not name follow. */
  order: readonly string[];
}

function configuredList(values: readonly string[] | undefined): string[] {
  return (values || []).map((value) => value.trim()).filter(Boolean);
}

/**
 * An agent as the rule reads it: a `group` label that is empty after
 * trimming is no group at all. The gateway sends the label's value as the
 * agent's `group` field when the label is present, and the role when it is
 * absent, so a blank label is read as an absent one: the role stands in.
 */
function withoutBlankGroupLabel<T extends AgentSectionFields>(agent: T): T {
  const label = agent.labels?.group;
  if (label === undefined || label === null || label.trim()) return agent;
  return { ...agent, group: agent.role };
}

/**
 * The one section rule: the host's `agent_list.group_by` selectors where its
 * console configuration names any (searched from the chain's root down), then
 * the root's explicit group (host label, presentation field, legacy label),
 * then the default: the configuration's fallback group when it names
 * selectors, else the root's bucket.
 */
export function agentSectionRule(config: ConsoleAgentListConfig | null | undefined): AgentSectionRule {
  const selectors = configuredList(config?.group_by);
  const configuredOrder = configuredList(config?.section_order);
  const fallback = config?.fallback_group?.trim() || "Agents";
  const selectedGroup = (agent: AgentSectionFields): string | null => {
    if (!selectors.length) return null;
    const candidate = withoutBlankGroupLabel(agent);
    for (const selector of selectors) {
      const value = agentSelectorValue(candidate, selector);
      if (value) return value;
    }
    return null;
  };
  return {
    selectedGroup,
    sectionOf(chain) {
      const root = chain[0];
      if (!root) return selectors.length > 0 ? fallback : "Domains";
      for (const candidate of chain) {
        const value = selectedGroup(candidate);
        if (value) return value;
      }
      const explicit = explicitAgentGroup(root);
      if (explicit) return sectionOfExplicitGroup(explicit);
      return selectors.length > 0 ? fallback : bucketOf(withoutBlankGroupLabel(root));
    },
    order: selectors.length > 0
      ? configuredOrder
      : configuredOrder.length > 0 ? [...configuredOrder, ...AGENT_BUCKET_ORDER] : AGENT_BUCKET_ORDER,
  };
}

/** One rule object per configuration object, so a render passes the same rule. */
const ruleByConfig = new WeakMap<ConsoleAgentListConfig, AgentSectionRule>();
const DEFAULT_RULE = agentSectionRule(null);

/** The section rule for a console configuration (cached per object). */
export function agentSectionRuleFor(config: ConsoleAgentListConfig | null | undefined): AgentSectionRule {
  if (!config) return DEFAULT_RULE;
  const cached = ruleByConfig.get(config);
  if (cached) return cached;
  const rule = agentSectionRule(config);
  ruleByConfig.set(config, rule);
  return rule;
}

/** Section names in a rule's order (case-insensitive); names the order does
 * not list follow, alphabetically, as the sidebar lists them. */
export function orderSections(names: Iterable<string>, order: readonly string[]): string[] {
  const rank = new Map(order.map((name, index) => [name.toLowerCase(), index] as const));
  return Array.from(new Set(names)).sort((a, b) => {
    const ar = rank.get(a.toLowerCase()) ?? Number.MAX_SAFE_INTEGER;
    const br = rank.get(b.toLowerCase()) ?? Number.MAX_SAFE_INTEGER;
    return ar !== br ? ar - br : compareDisplayNames(a, b);
  });
}

/**
 * An agent's spawn chain, root first, from a map of each agent's spawn
 * parent. A cycle stops at the first agent seen twice.
 */
export function spawnChain<T extends { member_id: string }>(
  agent: T,
  parentOf: (memberId: string) => T | undefined,
): T[] {
  const chain: T[] = [];
  const seen = new Set<string>();
  let current: T | undefined = agent;
  while (current && !seen.has(current.member_id)) {
    seen.add(current.member_id);
    chain.push(current);
    current = parentOf(current.member_id);
  }
  return chain.reverse();
}
