import { memberReferenceKeys, nestedMobIdsOfMembers } from "../../../packages/console-core/src/member-ref";
import type { ConsoleAgent } from "../types";

function hints(agent: ConsoleAgent) {
  return [agent.label, agent.identity, agent.member_id, agent.role].filter(Boolean).join(" ").toLowerCase();
}

function workerWords(words: string): boolean {
  return words.includes("worker") || words.includes("delegate") || words.includes("helper");
}

export function isCommanderLike(agent: ConsoleAgent): boolean {
  const words = hints(agent);
  return !workerWords(words) && (words.includes("commander") || words.includes("coordinator"));
}

const compact = (value: string) => value.replace(/[^a-z0-9]+/g, "");

/** The roster's order breaks ties between names and between wired hosts
 * of the same kind. Index it once, instead of testing every worker against
 * every member for each search, activity filter or roster snapshot. */
function indexHosts(agents: readonly ConsoleAgent[]) {
  const nested = nestedMobIdsOfMembers(agents);
  const exact = new Map<string, number[]>();
  const loose = new Map<string, number[]>();
  let longest = 0;
  const add = (index: Map<string, number[]>, name: string, position: number) => {
    if (!name) return;
    const matches = index.get(name);
    if (!matches) index.set(name, [position]);
    else if (matches[matches.length - 1] !== position) matches.push(position);
  };
  function addKey(key: string | undefined, position: number) {
    if (!key) return;
    if (nested.size) add(exact, key, position);
    const lower = key.toLowerCase();
    const short = compact(lower);
    // Every loose lookup also checks its compact spelling. The compact
    // list already contains every literal hit, unless that spelling is empty.
    add(loose, short || lower, position);
    longest = Math.max(longest, short.length);
  }
  const priority = agents.map((agent, position) => {
    const { identity, member_id, agent_id } = agent;
    addKey(identity, position);
    if (member_id !== identity) addKey(member_id, position);
    if (agent_id !== identity && agent_id !== member_id) addKey(agent_id, position);
    const words = hints(agent);
    return workerWords(words) ? 2 : words.includes("commander") || words.includes("coordinator") ? 0 : 1;
  });
  const matches = new Map<string, readonly number[]>();
  function resolve(reference: string): readonly number[] {
    const known = matches.get(reference);
    if (known) return known;
    // Each list is already unique and in roster order. Only distinct
    // matching lists need a union and sort.
    let firstMatch: number[] | undefined;
    let union: Set<number> | undefined;
    const include = (positions: number[] | undefined) => {
      if (!positions || positions === firstMatch) return;
      if (!firstMatch) {
        firstMatch = positions;
        return;
      }
      union ??= new Set(firstMatch);
      for (const position of positions) union.add(position);
    };
    const lookup = nested.size ? memberReferenceKeys(reference, nested) : null;
    if (lookup?.nested) {
      // A member of a listed nested mob can only match inside that mob.
      for (const key of lookup.keys) include(exact.get(key));
    } else {
      // Legacy references can split an id across adjacent tokens. Their
      // full compact spelling is the sequence spanning all nonempty parts.
      const lower = reference.toLowerCase();
      const parts: string[] = [];
      for (const token of lower.split(/[/:#\s]+/)) {
        if (!token) continue;
        const part = compact(token);
        if (part) parts.push(part);
        else include(loose.get(token));
      }
      if (!parts.length) include(loose.get(lower));
      for (let first = 0; first < parts.length; first++) {
        let sequence = "";
        for (let end = first; end < parts.length; end++) {
          sequence += parts[end];
          if (sequence.length > longest) break;
          include(loose.get(sequence));
        }
      }
    }
    const result = union ? Array.from(union).sort((a, b) => a - b) : firstMatch ?? [];
    matches.set(reference, result);
    return result;
  }
  return { priority, resolve };
}

type HostIndex = ReturnType<typeof indexHosts>;
const indices = new WeakMap<readonly ConsoleAgent[], HostIndex>();

function defaultDelegate(agent: ConsoleAgent): boolean {
  if (agent.labels?.group?.trim() || agent.labels?.console_group?.trim()) return false;
  const role = (agent.role || "").toLowerCase();
  const group = (agent.group || "").toLowerCase();
  return !group || group === role || group === "worker" || group === "delegate" || group.includes("helper");
}

export function isSpawnedDelegateLike(agent: ConsoleAgent, host: ConsoleAgent | null): boolean {
  if (!workerWords(hints(agent))) return false;
  if (defaultDelegate(agent)) return true;
  if (!host || !agent.wired_to?.length) return false;
  const index = indexHosts([host]);
  return agent.wired_to.some(reference => index.resolve(reference).length > 0);
}

export function findSpawnHost(agent: ConsoleAgent, agents: readonly ConsoleAgent[], commander: ConsoleAgent | null): ConsoleAgent | null {
  const labels = agent.labels;
  // Only worker-specific references or a commander fallback need the
  // hints. A side chat or spawned child still resolves its direct parent.
  const hostIdentity = labels?.delegate_host_identity || labels?.host_identity || labels?.parent_identity;
  const worker = Boolean(commander || hostIdentity || agent.wired_to?.length) && workerWords(hints(agent));
  const explicit = worker && hostIdentity;
  const wired = worker ? agent.wired_to : undefined;
  if (agent.side_chat_of || labels?.spawned_by || explicit || wired?.length) {
    let index = indices.get(agents);
    if (!index) {
      index = indexHosts(agents);
      indices.set(agents, index);
    }
    const differentMember = (position: number) => agents[position].member_id !== agent.member_id;
    for (const reference of [agent.side_chat_of, labels?.spawned_by, explicit]) {
      if (!reference) continue;
      const first = index.resolve(reference).find(differentMember);
      if (first !== undefined) return agents[first];
    }
    // A wired commander takes precedence over a non-worker, then a worker.
    let best: number | undefined;
    for (const peer of wired ?? []) {
      for (const position of index.resolve(peer)) {
        if (!differentMember(position)) continue;
        if (best === undefined || index.priority[position] < index.priority[best]
          || (index.priority[position] === index.priority[best] && position < best)) best = position;
      }
    }
    if (best !== undefined) return agents[best];
  }
  if (worker && commander && commander.member_id !== agent.member_id && defaultDelegate(agent)) return commander;
  return null;
}
