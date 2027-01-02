import type { ConsoleAgent } from "../types";
import { memberReferenceKeys, nestedMobIdsOfMembers } from "../../../packages/console-core/src/member-ref";

/**
 * The roster's agent a peer key names: by the key itself, else by its last
 * path segment ("team/role/member"). A key that starts with a listed nested
 * mob names that mob's member only, never a member of the same name in
 * another mob.
 */
export function peerDirectory(agents: readonly ConsoleAgent[]) {
  const exact = new Map<string, ConsoleAgent>();
  // Only keys first claimed by an agent_id can differ during path lookup.
  // Null blocks that alias until a member actually owns the key.
  const pathOverrides = new Map<string, ConsoleAgent | null>();
  const nested = nestedMobIdsOfMembers(agents);
  function member(key: string | undefined, agent: ConsoleAgent) {
    if (!key) return;
    if (!exact.has(key)) exact.set(key, agent);
    else if (pathOverrides.get(key) === null) pathOverrides.set(key, agent);
  }
  for (const agent of agents) {
    const { identity, member_id, agent_id } = agent;
    member(identity, agent);
    if (member_id !== identity) member(member_id, agent);
    if (agent_id && agent_id !== identity && agent_id !== member_id && !exact.has(agent_id)) {
      exact.set(agent_id, agent);
      pathOverrides.set(agent_id, null);
    }
  }
  return (key: string) => {
    const direct = exact.get(key);
    if (direct) return direct;
    for (const candidate of memberReferenceKeys(key, nested).keys) {
      const match = pathOverrides.has(candidate) ? pathOverrides.get(candidate) : exact.get(candidate);
      if (match) return match;
    }
    return undefined;
  };
}

export type FindPeer = ReturnType<typeof peerDirectory>;
