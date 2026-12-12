import type { ConsoleAgent } from "../types";
import { memberReferenceKeys, nestedMobIdsOfMembers } from "../../../packages/console-core/src/member-ref";

/**
 * The roster's agent a peer key names: by the key itself, else by its last
 * path segment ("team/role/member"). A key that starts with a listed nested
 * mob names that mob's member only, never a member of the same name in
 * another mob.
 */
export function peerDirectory(agents: readonly ConsoleAgent[]) {
  const members = new Map<string, ConsoleAgent>();
  const exact = new Map<string, ConsoleAgent>();
  const nested = nestedMobIdsOfMembers(agents);
  // Preserve roster order when aliases collide. agent_id is an exact
  // match only and must never leak across a nested mob boundary.
  for (const agent of agents) {
    for (const reference of [agent.identity, agent.member_id]) {
      if (!reference) continue;
      if (!members.has(reference)) members.set(reference, agent);
      if (!exact.has(reference)) exact.set(reference, agent);
    }
    if (agent.agent_id && !exact.has(agent.agent_id)) exact.set(agent.agent_id, agent);
  }
  return (key: string) => {
    const direct = exact.get(key);
    if (direct) return direct;
    for (const candidate of memberReferenceKeys(key, nested).keys) {
      const match = members.get(candidate);
      if (match) return match;
    }
    return undefined;
  };
}

export type FindPeer = ReturnType<typeof peerDirectory>;
