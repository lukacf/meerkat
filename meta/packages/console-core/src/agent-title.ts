// How the console names an agent for people: one function for every
// surface (the stock console, the kit's name fallback and the shared-host
// builders), so one agent has one name everywhere. Pure, with no runtime
// imports, so every test bundle can include it by a relative path.

import { memberDisplayName, memberNameInMob } from "./member-ref";

/** The fields an agent name is built from. */
export interface AgentTitleSource {
  label?: string | null;
  identity?: string | null;
  member_id?: string | null;
  agent_id?: string | null;
  labels?: Readonly<Record<string, string | undefined>> | null;
  role?: string | null;
  group?: string | null;
  /**
   * The mob the agent is a member of, as its row names it. A member of a mob
   * other than the console's own carries its mob in its identity
   * (`<mob id>/<member name>`); the name is then read from the member name
   * alone.
   */
  mob_id?: string | null;
}

const KEY_PREFIXES = ["identity:", "agent:", "member:"];

/** A key without its kind prefix: "identity:support-triage" reads
 * "support-triage". */
export function stripAgentKeyPrefix(key: string): string {
  const trimmed = key.trim();
  const lower = trimmed.toLowerCase();
  // The prefixes are ASCII. Advance over them in the original string too,
  // preserving the spelling of the name and a final prefix with no name.
  let start = 0;
  while (true) {
    const prefix = KEY_PREFIXES.find(value => lower.startsWith(value, start));
    if (!prefix || start + prefix.length >= trimmed.length) return trimmed.slice(start);
    start += prefix.length;
  }
}

/** What an agent is, for people: its role, else its group, capitalized ("Reviewer"); empty when it has neither. */
export function agentKindLabel(agent: Pick<AgentTitleSource, "role" | "group">): string {
  const kind = (agent.role || agent.group || "").trim().replace(/[_-]+/g, " ").replace(/\s+/g, " ");
  return kind ? kind[0]!.toUpperCase() + kind.slice(1) : "";
}

/**
 * Whether a piece of an identity reads as a generated id rather than a word:
 * eight or more characters with a digit, other than a word with a short
 * number ("worker2024"). Mob names ([`mobDisplayName`](./mobs.ts)) read ids
 * by the same rule.
 */
export function isOpaqueIdPart(part: string): boolean {
  return part.length >= 8 && /\d/.test(part) && !/^\p{L}+\d{1,4}$/u.test(part);
}

function trimmedId(value: unknown): string {
  return typeof value === "string" ? value.trim() : "";
}

/**
 * The name to show for an agent, for people. Its display name when it has
 * one. Without one (its label is just one of its ids), the id loses its kind
 * prefix (identity:, agent:, member:) and a readable rest reads as words
 * ("identity:queue-agent" reads "Queue agent", "router:main" reads "Router
 * main"), while a generated id reads as the agent's kind and the id's last
 * six characters ("Reviewer 4e5f60"). A member of a nested mob is named by
 * its member name, never by its mob and name ("research-team/reviewer" of the
 * mob "research-team" reads "Reviewer"). The raw identity belongs in a
 * tooltip or a copy action, not in the name.
 */
export function agentDisplayTitle(agent: AgentTitleSource): string {
  const label = (agent.label || "").trim();
  // A label matching any key still needs formatting. Only a missing
  // label needs the first available key in roster priority order.
  if (label && label !== trimmedId(agent.identity) && label !== trimmedId(agent.member_id)
    && label !== trimmedId(agent.agent_id) && label !== trimmedId(agent.labels?.agent_identity)) return label;
  const id = label || trimmedId(agent.identity) || trimmedId(agent.member_id)
    || trimmedId(agent.agent_id) || trimmedId(agent.labels?.agent_identity);
  const bare = memberNameInMob(stripAgentKeyPrefix(id), agent.mob_id?.trim());
  // An email already reads as a person's address; it is not an agent key.
  if (bare.includes("@")) return bare;
  const parts = bare.split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  if (parts.length === 0) return id || "Agent";
  if (parts.some(isOpaqueIdPart)) {
    return `${agentKindLabel(agent) || "Agent"} ${parts.join("").slice(-6).toLowerCase()}`;
  }
  const words = parts.join(" ");
  return words[0]!.toUpperCase() + words.slice(1);
}

/**
 * The name to show for an identity no roster row names (a member that left,
 * a peer the caller cannot list): {@link agentDisplayTitle} of the member
 * name, the mob dropped when the identity is a member's of a listed nested
 * mob (`nested`: the ids of the listed mobs other than the console's own).
 */
export function identityDisplayTitle(
  identity: string,
  nested?: ReadonlySet<string> | null,
  kind?: Pick<AgentTitleSource, "role" | "group">,
): string {
  const key = identity.trim();
  const name = memberDisplayName(stripAgentKeyPrefix(key), nested);
  return agentDisplayTitle({ ...kind, label: name, identity: name });
}
