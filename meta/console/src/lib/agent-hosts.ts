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
  const priority = agents.map((agent, position) => {
    for (const key of [agent.identity, agent.member_id, agent.agent_id]) {
      if (!key) continue;
      const lower = key.toLowerCase();
      const short = compact(lower);
      add(exact, key, position);
      add(loose, lower, position);
      add(loose, short, position);
      longest = Math.max(longest, short.length);
    }
    const words = hints(agent);
    return workerWords(words) ? 2 : words.includes("commander") || words.includes("coordinator") ? 0 : 1;
  });
  const matches = new Map<string, readonly number[]>();
  function resolve(reference: string): readonly number[] {
    const known = matches.get(reference);
    if (known) return known;
    const found = new Set<number>();
    const include = (indices: number[] | undefined) => {
      if (indices) for (const position of indices) found.add(position);
    };
    const lookup = memberReferenceKeys(reference, nested);
    if (lookup.nested) {
      // A member of a listed nested mob can only match inside that mob.
      for (const key of lookup.keys) include(exact.get(key));
    } else {
      // Legacy peer references can carry a namespace and a suffix, or
      // split the host's id across several adjacent tokens.
      const lower = reference.toLowerCase();
      include(loose.get(lower));
      include(loose.get(compact(lower)));
      const tokens = lower.split(/[/:#\s]+/).filter(Boolean);
      for (const token of tokens) include(loose.get(token));
      const parts = tokens.map(compact).filter(Boolean);
      for (let first = 0; first < parts.length; first++) {
        let sequence = "";
        for (let end = first; end < parts.length; end++) {
          sequence += parts[end];
          if (sequence.length > longest) break;
          include(loose.get(sequence));
        }
      }
    }
    const result = Array.from(found).sort((a, b) => a - b);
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
  const worker = workerWords(hints(agent));
  const explicit = worker && (labels?.delegate_host_identity || labels?.host_identity || labels?.parent_identity);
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
