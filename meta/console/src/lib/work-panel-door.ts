import { displayAgentGroup } from "./agent-buckets";
import { agentDisplayTitle } from "../../../packages/console-core/src/agent-title";
import { compareDisplayNames } from "../../../packages/console-core/src/display-order";
import type { ConsoleAgent } from "../types";
import { isAgentRetired } from "./agent-status";

// The docked Work panel shows the work graph of the launch mob's door and
// names no row. A work item is reassigned within the mob whose graph the
// panel shows: the page refuses an assignee behind another door before any
// request, in words that say why.

/** How a row key is addressed: the mob whose door serves it, or null for the launch mob's door. */
export type WorkPanelDoor = (rowKey: string) => { mobId: string | null };

/**
 * What the page says in place of a reassign of the docked Work panel to
 * `identity`, or null when the reassign is sent. `team` is the name for
 * people of the team whose work the panel shows. An agent behind a door of
 * its own is an agent of another team; a name the page does not know is
 * left to the gateway, which answers for the panel's own team.
 */
export function workPanelReassignRefusal(identity: string, door: WorkPanelDoor, team: string): string | null {
  if (door(identity).mobId === null) return null;
  return `The Work panel shows the work of ${team}. ${identity} is an agent of another team, and a work item is reassigned within its own team. Nothing was sent.`;
}

/** The same door check as submission. A display name can name agents
 * on several teams, or several members of the same team. Always show
 * and send the exact identity from the selected row. */
export function workPanelAssignees(agents: readonly ConsoleAgent[], door: WorkPanelDoor) {
  const seen = new Set<string>();
  const options = [];
  for (const agent of agents) {
    const key = (agent.identity || agent.agent_id)?.trim();
    if (!key || seen.has(key) || isAgentRetired(agent) || door(key).mobId !== null) continue;
    seen.add(key);
    const label = agentDisplayTitle(agent);
    const group = displayAgentGroup(agent);
    const detail = [group || agent.role, key].filter(Boolean).join(" · ");
    const search = [label, key, group, agent.group, agent.role].join(" ").toLowerCase();
    options.push({ key, label, detail, search });
  }
  return options.sort((a, b) => compareDisplayNames(a.label, b.label) || compareDisplayNames(a.key, b.key));
}
