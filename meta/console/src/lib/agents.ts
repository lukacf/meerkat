import {
  type IdentityStatusRow,
  normalizeIdentityStatusRow,
  normalizeResponsePhase,
  normalizeSidebarWatchFields,
  normalizeUnobservedFacts,
} from "@console-core";
import type { ConsoleAgent, ConsoleExperience, ConsoleExperienceAgentSnapshotRow } from "../types";
import { agentDisplayTitle } from "../../../packages/console-core/src/agent-title";
import { parseNestedMemberIdentity } from "../../../packages/console-core/src/member-ref";

/// Alias to canonical identity for one roster. Built once per roster change
/// and consulted per frame; the per-frame path used to rebuild a four-entry
/// alias array for every agent (160 agents x 20 frames/s).
export type ConsoleIdentityAliasMap = Map<string, string>;

export function buildConsoleIdentityAliasMap(agents: ConsoleAgent[]): ConsoleIdentityAliasMap {
  const map: ConsoleIdentityAliasMap = new Map();
  for (const agent of agents) {
    const canonical = (agent.identity || agent.member_id || agent.agent_id || "").trim();
    if (!canonical) continue;
    const labelIdentity =
      typeof agent.labels?.agent_identity === "string"
        ? agent.labels.agent_identity.trim()
        : "";
    for (const alias of [agent.identity, agent.member_id, agent.agent_id, labelIdentity]) {
      const key = alias?.trim();
      // First roster entry wins, matching the linear scan's precedence.
      if (key && !map.has(key)) map.set(key, canonical);
    }
  }
  return map;
}

export function canonicalConsoleIdentityFromMap(
  identity: string | undefined,
  aliases: ConsoleIdentityAliasMap,
): string {
  const normalized = identity?.trim() || "";
  if (!normalized) return "";
  return aliases.get(normalized) ?? normalized;
}

export function canonicalConsoleIdentity(
  identity: string | undefined,
  agents: ConsoleAgent[],
): string {
  const normalized = identity?.trim() || "";
  if (!normalized) return "";
  for (const agent of agents) {
    const labelIdentity =
      typeof agent.labels?.agent_identity === "string"
        ? agent.labels.agent_identity.trim()
        : "";
    const aliases = [
      agent.identity,
      agent.member_id,
      agent.agent_id,
      labelIdentity,
    ]
      .filter((value): value is string => Boolean(value?.trim()))
      .map((value) => value.trim());
    if (!aliases.includes(normalized)) continue;
    return (agent.identity || agent.member_id || agent.agent_id || normalized).trim();
  }
  return normalized;
}

function normalizeModelCapabilities(entry: unknown): { image_input: boolean } {
  const record = entry && typeof entry === "object" ? entry as Record<string, unknown> : {};
  const caps = record.model_capabilities && typeof record.model_capabilities === "object"
    ? record.model_capabilities as Record<string, unknown>
    : {};
  return { image_input: caps.image_input === true };
}

/** A roster row's advisory last activity time; anything but a non-negative finite number reads as unknown. */
export function normalizeLastActivityMs(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : undefined;
}

// The one naming function lives in console-core (no runtime imports), so
// every surface and every test bundle shares it.
export { agentDisplayTitle, agentKindLabel } from "../../../packages/console-core/src/agent-title";

/// What an agent is doing while it answers, in words: "writing a reply",
/// "running a tool", "starting a reply". The roster and the composer footer
/// say the same. Empty for no phase.
export function responsePhaseWords(phase: string | null | undefined): string {
  switch (phase) {
    case "generating":
      return "writing a reply";
    case "tool-executing":
      return "running a tool";
    case "waiting":
      return "starting a reply";
    default:
      return "";
  }
}

/**
 * An agent's entry in the panels' name directory, named the way the sidebar
 * names it ({@link agentDisplayTitle}), so a panel and the sidebar never
 * call the same agent two different things.
 */
export function agentDirectoryEntry(
  agent: Pick<ConsoleAgent, "label" | "identity" | "member_id" | "agent_id" | "session_id" | "labels" | "role" | "group" | "mob_id">,
): { id: string; label: string; role?: string; aliases: (string | undefined)[]; mobId?: string } {
  return {
    id: agent.identity || agent.agent_id,
    label: agentDisplayTitle(agent),
    role: agent.role,
    aliases: [agent.member_id, agent.agent_id, agent.session_id],
    ...(agent.mob_id ? { mobId: agent.mob_id } : {}),
  };
}

// These depend only on the roster. Format each name once, including
// when the ledger later adds peer IDs to the directory. Keep panel IDs
// raw and in roster order, including duplicates. Peer labels instead use
// trimmed keys, with the last identity winning over any member alias.
export function prepareRosterNames(agents: readonly ConsoleAgent[]) {
  const peerLabels = new Map<string, string>();
  const panelVisibleIdentities: string[] = [];
  const watchedIdentities = new Set<string>();
  const labels = new Array<string>(agents.length);
  const directoryEntries = agents.map((agent, index) => {
    if (agent.identity) panelVisibleIdentities.push(agent.identity);
    if (agent.member_id) panelVisibleIdentities.push(agent.member_id);
    if (agent.agent_id) panelVisibleIdentities.push(agent.agent_id);
    const watchedKey = agent.identity || agent.member_id;
    if (agent.watched && watchedKey) watchedIdentities.add(watchedKey);

    const entry = agentDirectoryEntry(agent);
    labels[index] = entry.label;
    if (entry.label) {
      const identity = agent.identity?.trim();
      if (identity) peerLabels.set(identity, entry.label);
      const memberId = agent.member_id?.trim();
      if (memberId && !peerLabels.has(memberId)) peerLabels.set(memberId, entry.label);
    }
    return entry;
  });
  const preparedName = rosterNameLookup(agents, labels);
  return { peerLabels, panelVisibleIdentities, watchedIdentities, directoryEntries, preparedName };
}

// Keep only the label references with the panel. A callback closing over
// the entire directory would also retain old aliases after a refresh.
function rosterNameLookup(agents: readonly ConsoleAgent[], labels: readonly string[]) {
  // Identity and member aliases can collide. Only reuse a label for the
  // exact roster row that supplied it, even in a filtered or reordered view.
  return (agent: ConsoleAgent, index: number) =>
    agents[index] === agent ? labels[index] : undefined;
}

/** The first well-formed last activity time among a row's sources, as an agent field. */
function lastActivityField(...values: unknown[]): Pick<ConsoleAgent, "last_activity_ms"> {
  for (const value of values) {
    const at = normalizeLastActivityMs(value);
    if (at !== undefined) return { last_activity_ms: at };
  }
  return {};
}

// A parked session is dormant on the wire. Carry its typed hold to every
// roster surface, keeping the operator commands on the inspection record.
function rosterState(row: IdentityStatusRow): string {
  return row.session_repair ? "needs_repair" : row.state;
}

/// Periodic experience refreshes rebuild every agent record. Keep unchanged
/// records (and the list, when nothing changed) so the roster, transcripts
/// and panels memoised on them do not re-render or re-derive.
export function internAgents(current: ConsoleAgent[], next: ConsoleAgent[]): ConsoleAgent[] {
  // At startup there is nothing to reuse. Keep the list separate from the
  // loader's result without serializing every agent for an empty lookup.
  if (!next.length) return current.length ? [] : current;
  if (!current.length) return next.slice();

  const entries = current.map((agent) => [JSON.stringify(agent), agent] as const);
  const byKey = new Map(entries);
  // Most refreshes keep the same order. Compare the full JSON directly to
  // avoid hashing it a second time. With duplicate keys the last row wins.
  const unique = byKey.size === entries.length;
  let changed = next.length !== current.length;
  const interned = next.map((agent, index) => {
    const key = JSON.stringify(agent);
    const entry = entries[index];
    const prior = unique && entry && entry[0] === key ? entry[1] : byKey.get(key);
    if (!prior || prior !== current[index]) changed = true;
    return prior ?? agent;
  });
  return changed ? interned : current;
}

export function normalizeAgents(
  experience: ConsoleExperience | null,
  modules: unknown[]
): ConsoleAgent[] {
  const identityStatusRows = Array.isArray(experience?.identity_status?.rows)
    ? experience.identity_status.rows
    : [];
  const snapshotAgents = experience?.agent_sidebar?.live_snapshot?.agents;
  if (Array.isArray(snapshotAgents) && snapshotAgents.length > 0) {
    const normalizedIdentityStatusRows: IdentityStatusRow[] = [];
    const identityStatusByIdentity = new Map<string, IdentityStatusRow>();
    // Model capabilities only exist on the raw status. Preserve the first
    // matching row for them and the last matching row for normalized fields.
    const firstRawStatus = new Map<string | undefined, IdentityStatusRow>();
    for (const entry of identityStatusRows) {
      const row = normalizeIdentityStatusRow(entry);
      if (!firstRawStatus.has(row?.identity)) firstRawStatus.set(row?.identity, entry);
      if (!row) continue;
      normalizedIdentityStatusRows.push(row);
      identityStatusByIdentity.set(row.identity, row);
    }
    const agents: ConsoleAgent[] = snapshotAgents.map((entry: ConsoleExperienceAgentSnapshotRow) => {
      const entryMobId = typeof entry.mob_id === "string" ? entry.mob_id.trim() : "";
      const labelIdentity = entry.labels && typeof entry.labels === "object" ? entry.labels.agent_identity : undefined;
      let durableAgentIdentity = typeof labelIdentity === "string" ? labelIdentity.trim() : "";
      let statusRow: IdentityStatusRow | null | undefined;
      // The raw snapshot keys only need trimming to join a status row or
      // check a durable label. Preserve their original spellings below.
      if (identityStatusByIdentity.size || (entryMobId && durableAgentIdentity)) {
        const identity = typeof entry.identity === "string" ? entry.identity.trim() : "";
        const member = typeof entry.member_id === "string" ? entry.member_id.trim() : "";
        // A nested member never borrows a primary member's identity or status.
        if (entryMobId && durableAgentIdentity && parseNestedMemberIdentity(identity || member)?.mobId === entryMobId) {
          durableAgentIdentity = "";
        }
        statusRow = identityStatusByIdentity.get(durableAgentIdentity) ||
          identityStatusByIdentity.get(identity) || identityStatusByIdentity.get(member);
      }
      statusRow ??= normalizeIdentityStatusRow(entry);
      const watchFields = normalizeSidebarWatchFields(entry);
      const responsePhase = normalizeResponsePhase(entry.response_phase);
      const modelCapabilities = entry.model_capabilities !== undefined
        ? normalizeModelCapabilities(entry)
        : normalizeModelCapabilities(firstRawStatus.get(statusRow?.identity));

      // Assign optional fields in wire projection order. internAgents
      // compares the resulting JSON, including the order of present keys.
      const agent: ConsoleAgent = {
        ...(statusRow?.identity
          ? { identity: statusRow.identity }
          : durableAgentIdentity
            ? { identity: durableAgentIdentity }
            : entry.identity
              ? { identity: String(entry.identity) }
              : {}),
        agent_id: String(entry.agent_id || statusRow?.identity || durableAgentIdentity || entry.identity || entry.member_id || ""),
        member_id: String(entry.member_id || statusRow?.identity || entry.identity || entry.agent_id || ""),
        ...(typeof entry.session_id === "string" && entry.session_id.trim() ? { session_id: entry.session_id.trim() } : {}),
        label: String(entry.label || statusRow?.display_name || entry.display_name || statusRow?.identity || entry.identity || entry.member_id || entry.agent_id || "unknown"),
        kind: String(entry.kind || statusRow?.role || entry.role || "module_agent"),
      };
      if (statusRow?.role !== undefined) agent.role = statusRow.role;
      else if (entry.role !== undefined) agent.role = String(entry.role);
      if (statusRow?.state !== undefined) agent.state = rosterState(statusRow);
      else if (entry.state !== undefined) agent.state = String(entry.state);
      if (statusRow?.addressability) agent.addressability = statusRow.addressability;
      if (statusRow?.generation !== undefined) agent.generation = statusRow.generation;
      if (statusRow?.progress !== undefined) agent.progress = statusRow.progress;
      if (entry.response_phase === null || responsePhase !== null) agent.response_phase = responsePhase;
      if (entry.wired_to !== undefined) agent.wired_to = entry.wired_to as string[];
      if (statusRow?.labels && Object.keys(statusRow.labels).length > 0) agent.labels = statusRow.labels;
      else if (entry.labels !== undefined) agent.labels = entry.labels as Record<string, string>;
      if (typeof entry.presentation_group === "string" && entry.presentation_group.trim()) {
        agent.presentation_group = entry.presentation_group;
      }
      if (entry.group !== undefined) agent.group = String(entry.group);
      if (entry.subgroup !== undefined) agent.subgroup = String(entry.subgroup);
      if (entry.addressable !== undefined) agent.addressable = Boolean(entry.addressable);
      else if (statusRow?.addressability) agent.addressable = statusRow.addressability === "addressable";
      if (entry.affordances !== undefined) agent.affordances = entry.affordances;
      const sideChatOf = typeof entry.side_chat_of === "string" ? entry.side_chat_of.trim() : "";
      if (sideChatOf) agent.side_chat_of = sideChatOf;
      const audience = entry.side_chat_audience;
      if (audience === "private_to_you" || audience === "private_to_creator" || audience === "shared") {
        agent.side_chat_audience = audience;
      }
      const activity = normalizeLastActivityMs(entry.last_activity_ms) ?? statusRow?.last_activity_ms;
      if (activity !== undefined) agent.last_activity_ms = activity;
      if (entryMobId) agent.mob_id = entryMobId;
      agent.model_capabilities = modelCapabilities;
      Object.assign(agent, watchFields);
      const unobserved = normalizeUnobservedFacts(entry.unobserved) ?? statusRow?.unobserved;
      if (unobserved) agent.unobserved = unobserved;
      return agent;
    });
    // A status row already represented by the corresponding snapshot
    // identity cannot append another member, even with duplicate aliases.
    // Only build the case-insensitive index when this direct check misses.
    if (normalizedIdentityStatusRows.every((row, index) => row.identity === agents[index]?.identity)) return agents;

    const seen = new Set<string>();
    for (const agent of agents) {
      if (agent.identity) seen.add(agent.identity.toLowerCase());
      if (agent.member_id && agent.member_id !== agent.identity) seen.add(agent.member_id.toLowerCase());
      if (agent.agent_id && agent.agent_id !== agent.identity && agent.agent_id !== agent.member_id) {
        seen.add(agent.agent_id.toLowerCase());
      }
    }
    for (const statusRow of normalizedIdentityStatusRows) {
      if (seen.has(statusRow.identity.toLowerCase())) continue;
      const addressable = statusRow.addressability === "addressable";
      agents.push({
        identity: statusRow.identity,
        agent_id: statusRow.identity,
        member_id: statusRow.identity,
        label: String(statusRow.display_name || statusRow.identity),
        kind: String(statusRow.role || "identity"),
        ...(statusRow.role !== undefined ? { role: statusRow.role } : {}),
        state: rosterState(statusRow),
        addressability: statusRow.addressability,
        ...(statusRow.generation !== undefined ? { generation: statusRow.generation } : {}),
        ...(statusRow.progress !== undefined ? { progress: statusRow.progress } : {}),
        ...(statusRow.labels && Object.keys(statusRow.labels).length > 0 ? { labels: statusRow.labels } : {}),
        ...(statusRow.labels?.group ? { group: statusRow.labels.group } : {}),
        ...(statusRow.labels?.console_subgroup
          ? { subgroup: statusRow.labels.console_subgroup }
          : statusRow.labels?.org
            ? { subgroup: statusRow.labels.org }
            : {}),
        addressable,
        affordances: { can_send_message: addressable },
        model_capabilities: { image_input: false },
        ...lastActivityField(statusRow.last_activity_ms),
        ...(statusRow.unobserved ? { unobserved: statusRow.unobserved } : {}),
      });
      seen.add(statusRow.identity.toLowerCase());
    }
    return agents;
  }

  if (Array.isArray(identityStatusRows) && identityStatusRows.length > 0) {
    return identityStatusRows.map((entry) => {
      const statusRow = normalizeIdentityStatusRow(entry);
      const identity = statusRow?.identity || "";
      const modelCapabilities = normalizeModelCapabilities(entry);

      return {
        identity,
        agent_id: String(identity),
        member_id: identity ? `identity-only:${identity}` : "",
        ...(typeof statusRow?.session_id === "string" && statusRow.session_id.trim() ? { session_id: statusRow.session_id.trim() } : {}),
        label: String(statusRow?.display_name || identity || "unknown"),
        kind: String(statusRow?.role || "identity"),
        ...(statusRow?.role !== undefined ? { role: statusRow.role } : {}),
        ...(statusRow?.state !== undefined ? { state: rosterState(statusRow) } : {}),
        ...(statusRow?.addressability ? { addressability: statusRow.addressability } : {}),
        ...(statusRow?.generation !== undefined ? { generation: statusRow.generation } : {}),
        ...(statusRow?.progress !== undefined ? { progress: statusRow.progress } : {}),
        ...(statusRow?.labels && Object.keys(statusRow.labels).length > 0 ? { labels: statusRow.labels } : {}),
        addressable: false,
        affordances: { can_send_message: false },
        model_capabilities: modelCapabilities,
        ...lastActivityField(statusRow?.last_activity_ms),
        ...(statusRow?.unobserved ? { unobserved: statusRow.unobserved } : {}),
      };
    });
  }

  if (Array.isArray(modules) && modules.length > 0) {
    return modules.map((moduleId) => ({
      agent_id: String(moduleId),
      member_id: String(moduleId),
      label: String(moduleId),
      kind: "module_agent",
      model_capabilities: { image_input: false },
    }));
  }

  return [];
}
