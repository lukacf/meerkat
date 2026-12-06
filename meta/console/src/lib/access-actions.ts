// Console access permissions in words. The access controller's vocabulary
// is a closed list of keys (meerkat-meta access/model.rs); people read the
// words, and the key stays available as the tooltip and the option value.
// A key this console does not know is shown as it is.

const ACCESS_ACTION_WORDS: Readonly<Record<string, string>> = {
  "agent.view": "View agents",
  "agent.send": "Message agents",
  "schedule.manage": "Change agents' schedules",
  "agent.memory.read": "Read agent memory",
  "agent.memory.write": "Write agent memory",
  "agent.memory.delete": "Delete agent memory",
  "agent.memory.admin": "Administer agent memory",
  "operator.memory.read": "Read own operator memory",
  "operator.memory.read_any": "Read anyone's operator memory",
  "mob.memory.read": "Read team memory",
  "mob.memory.propose": "Propose team memory",
  "mob.memory.commit": "Commit team memory",
  "mob.memory.delete": "Remove team memory",
  "memory.quarantine.review": "Review quarantined memory",
  "agent.spawn": "Create agents",
  "agent.respawn": "Restart agents",
  "agent.retire": "Retire agents",
  "agent.reset": "Reset agents",
  "agent.tool_grants.manage": "Grant tools to agents",
  "agent.tools.assign": "Add single tools to agents",
  "agent.identity.create": "Create long-term agents",
  "agent.identity.manage": "Edit and archive long-term agents",
  "agent.identity.remove": "Remove long-term agents for good",
  "gating.view": "View approvals",
  "gating.decide": "Decide approvals",
  "decisions.view": "View durable decisions",
  "decisions.decide": "Decide durable decisions",
  "decisions.admin": "Administer durable decisions",
  "workgraph.view": "View work items",
  "workgraph.manage": "Manage work items",
  "mob.observe": "Watch team event streams",
  "runtime.admin": "Manage routing and wiring",
  "topology.view": "View topology",
  "topology.audit": "Read topology changes",
  "topology.connect": "Connect agents",
  "topology.disconnect": "Disconnect agents",
  "topology.reconnect": "Reconnect agents",
  "topology.bulk": "Change many connections at once",
  "topology.cross_authority": "Connect agents across teams",
  "mobpack.author": "Author team packages",
  "mobpack.deploy": "Deploy team packages",
  "audit.view": "Read the console audit log",
  "access.admin": "Administer console access",
  "extension.read": "Read extension state",
  "extension.edit": "Edit extension state",
  "extension.manage": "Manage extension state",
};

const FAMILY_WORDS: Readonly<Record<string, string>> = {
  agent: "agent",
  "agent.memory": "agent memory",
  "agent.tool_grants": "agent tool grant",
  "agent.tools": "agent tool",
  "agent.identity": "long-term agent",
  operator: "operator",
  "operator.memory": "operator memory",
  mob: "team",
  "mob.memory": "team memory",
  memory: "memory",
  "memory.quarantine": "quarantine",
  schedule: "schedule",
  gating: "approval",
  decisions: "durable decision",
  workgraph: "work item",
  runtime: "routing and wiring",
  topology: "topology",
  mobpack: "team package",
  access: "console access",
  audit: "audit",
  extension: "extension",
};

/** The words for a permission key, or for a pattern a rule may hold ("*"
 * reads "All actions", "agent.*" "All agent actions"); unknown keys come
 * back unchanged. */
export function accessActionLabel(action: string): string {
  if (action === "*") return "All actions";
  if (action.endsWith(".*")) {
    const prefix = action.slice(0, -2);
    const words = FAMILY_WORDS[prefix];
    return words ? `All ${words} actions` : `All ${prefix} actions`;
  }
  return ACCESS_ACTION_WORDS[action] ?? action;
}

/** Whether a rule's action entry is a pattern ("*", "agent.*"). */
export function isAccessActionPattern(action: string): boolean {
  return action === "*" || action.endsWith(".*");
}

/** The permission to add single tools to an agent beyond its profile. A
 * rule is about a tool by an action entry of its own, written
 * `agent.tools.assign:<tool name>` ({@link toolsAssignEntry}): an allow
 * rule gives the tools it names so, and no other. The action without a
 * tool, by its name or by a pattern that matches it, names no tool: in an
 * allow rule it gives none, and in a deny rule it denies every tool. A
 * person who adds a tool also needs {@link TOOL_HAND_BACK_ACTION} on the
 * agent; handing a tool back needs only that, and no tool. */
export const TOOLS_ASSIGN_ACTION = "agent.tools.assign";

/** The permission a person needs on the agent to add a tool to it (beside
 * the tool itself) and to hand an added tool back (alone). */
export const TOOL_HAND_BACK_ACTION = "agent.tool_grants.manage";

const TOOLS_ASSIGN_ENTRY_PREFIX = `${TOOLS_ASSIGN_ACTION}:`;

/** The action entry of a rule that is about one tool. */
export function toolsAssignEntry(tool: string): string {
  return `${TOOLS_ASSIGN_ENTRY_PREFIX}${tool}`;
}

/** The tool an action entry of a rule is about: the text after the colon
 * of `agent.tools.assign:<tool name>`, as it stands. The gateway reads it
 * so: it compares that text with a tool's name as a whole, so an entry
 * with space around the name names no tool of the host, and it is not
 * read here as the tool it resembles. Null for every other entry, and for
 * one with nothing after the colon: such an entry is no permission and no
 * tool. */
export function toolsAssignEntryTool(entry: string): string | null {
  if (!entry.startsWith(TOOLS_ASSIGN_ENTRY_PREFIX)) return null;
  const tool = entry.slice(TOOLS_ASSIGN_ENTRY_PREFIX.length);
  return tool.length > 0 ? tool : null;
}

/** A tool name of a rule as the access screen writes it: as it stands,
 * and between quotes where it has space at an end, so that such an entry
 * is seen as what is stored and not as the tool it resembles. */
export function toolNameShown(tool: string): string {
  return tool === tool.trim() ? tool : JSON.stringify(tool);
}

/** Whether the console has words for a permission key or pattern. */
export function isKnownAccessAction(action: string): boolean {
  return isAccessActionPattern(action) || Object.prototype.hasOwnProperty.call(ACCESS_ACTION_WORDS, action);
}
