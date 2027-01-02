// One status vocabulary for agents: whether an agent is working now, how
// healthy it is, and the words every surface shows for that. The sidebar,
// the roster, Health and the topology map read these rules instead of each
// keeping its own copy. Pure module (no React), so node test bundles can
// import it.

import type { Tone } from "../../../packages/console-components/src/panel-kit/tone";
import type { ConsoleAgent } from "../types";

/** Keep a useful group name, without repeating a role or section in the
 * singular or plural ("Lead · Leads"). Preserve distinct longer names. */
export function distinctAgentGroup(role: string, group: string, section?: string): string {
  const stem = (value: string) => value.trim().toLowerCase().replace(/s$/, "");
  const key = stem(group);
  return key && key !== stem(role) && (!section || key !== stem(section)) ? group : "";
}

/** The agent fields the status rules read. */
export type AgentStatusFields = Pick<ConsoleAgent, "state" | "response_phase" | "progress" | "labels" | "unobserved">;

/** The owner-reported response phases in which an agent is doing something. */
export const ACTIVE_RESPONSE_PHASES: ReadonlySet<string> = new Set(["waiting", "tool-executing", "generating"]);

/** Member states in which an agent has left the team or is leaving it. */
const RETIRED_STATES: ReadonlySet<string> = new Set(["retired", "retiring", "stopped", "completed"]);

/** The agent's member state word: trimmed, lower case. */
export function agentStateWord(agent: Pick<AgentStatusFields, "state">): string {
  return (agent.state || "").trim().toLowerCase();
}

/** Retired, retiring, stopped or completed: the agent no longer works for the team. */
export function isAgentRetired(agent: Pick<AgentStatusFields, "state">): boolean {
  return RETIRED_STATES.has(agentStateWord(agent));
}

/** Membership in the team, independent of an agent's current activity. */
export const AGENT_TYPE_NAMES = {
  all: "All agents",
  "long-lived": "Long-lived",
  helpers: "Helpers",
  retired: "Retired",
} as const;
export type AgentTypeFilter = keyof typeof AGENT_TYPE_NAMES;

/** Prefer the owner of the side chat. Use reported lineage, never a guess
 * from a name, role or wire, to decide whether an agent is a helper. */
export function agentParentReference(agent: ConsoleAgent, spawnedBy = agent.labels?.spawned_by): string {
  return agent.side_chat_of?.trim() || agent.labels?.side_chat_of?.trim() || spawnedBy?.trim() || "";
}

export function agentMembership(agent: ConsoleAgent): Exclude<AgentTypeFilter, "all"> {
  if (isAgentRetired(agent)) return "retired";
  return agentParentReference(agent) ? "helpers" : "long-lived";
}

/** Whether the owner reports a response phase in which the agent is doing something. */
export function hasActiveResponsePhase(agent: Pick<AgentStatusFields, "response_phase">): boolean {
  return typeof agent.response_phase === "string" && ACTIVE_RESPONSE_PHASES.has(agent.response_phase);
}

/**
 * What the owner's typed response phase says: `working` (a phase is
 * active), `quiet` (the owner reports no phase: null) or `unknown` (no
 * report). The sidebar's activity filter reads this, and never infers
 * activity from a member state or prose.
 */
export type ResponsePhaseActivity = "working" | "quiet" | "unknown";

export function responsePhaseActivity(agent: Pick<AgentStatusFields, "response_phase">): ResponsePhaseActivity {
  // Null is an owner-reported quiet phase; absent activity stays unknown.
  if (agent.response_phase === null) return "quiet";
  return hasActiveResponsePhase(agent) ? "working" : "unknown";
}

/** A broken member, a session held for repair or a stalled run cannot make progress. */
export function isAgentStuck(agent: Pick<AgentStatusFields, "state" | "progress">): boolean {
  return stuckInState(agent, agentStateWord(agent));
}

function stuckInState(agent: Pick<AgentStatusFields, "progress">, state: string): boolean {
  return state === "broken" || state === "needs_repair" || agent.progress?.health === "wedged";
}

export interface AgentWorkingOptions {
  /**
   * The console saw a run of this agent start and not end (the activity
   * ledger's open run span). It counts only while the owner reports no
   * phase at all and no idle run state: the owner's typed facts win.
   */
  openRun?: boolean;
}

/**
 * The one "working now" rule: the agent is in the team and not stuck, and
 * the owner reports an active response phase (starting, writing a reply,
 * running a tool) or an open run (`progress.run_state` "run_open"), or,
 * with no owner report, the console saw a run start that has not ended.
 * A live mark (the pulse) shows exactly when this holds.
 */
export function isAgentWorking(agent: AgentStatusFields, options: AgentWorkingOptions = {}): boolean {
  return workingInState(agent, agentStateWord(agent), options);
}

function workingInState(agent: AgentStatusFields, state: string, options: AgentWorkingOptions): boolean {
  if (RETIRED_STATES.has(state) || stuckInState(agent, state)) return false;
  if (hasActiveResponsePhase(agent)) return true;
  if (agent.progress?.run_state === "run_open") return true;
  return options.openRun === true
    && agent.response_phase === undefined
    && agent.progress?.run_state !== "idle";
}

/** How healthy an agent is, as one kind. */
export type AgentHealthKind =
  | "healthy"
  | "working"
  | "degraded"
  | "needs_repair"
  | "stalled"
  | "broken"
  | "retiring"
  | "retired"
  | "unobserved";

/** A mark's tone: the kit's tones, and `live` for an agent working now (A2.4). */
export type AgentStatusTone = Tone | "live";

export interface AgentHealth {
  kind: AgentHealthKind;
  /** The tone of its mark (A2.4): crit for stuck, warn for needs attention,
   * live for an agent working now. */
  tone: AgentStatusTone;
  /** The word people read: "Stalled", "Degraded", "Healthy". */
  word: string;
  /** Whether the health is a problem someone should look at. */
  problem: boolean;
}

const HEALTH: Readonly<Record<AgentHealthKind, AgentHealth>> = {
  healthy: { kind: "healthy", tone: "ok", word: "Healthy", problem: false },
  working: { kind: "working", tone: "live", word: "Working", problem: false },
  degraded: { kind: "degraded", tone: "warn", word: "Degraded", problem: true },
  needs_repair: { kind: "needs_repair", tone: "warn", word: "Needs repair", problem: true },
  stalled: { kind: "stalled", tone: "crit", word: "Stalled", problem: true },
  broken: { kind: "broken", tone: "crit", word: "Broken", problem: true },
  retiring: { kind: "retiring", tone: "neutral", word: "Retiring", problem: false },
  retired: { kind: "retired", tone: "neutral", word: "Retired", problem: false },
  unobserved: { kind: "unobserved", tone: "locked", word: "Not observed", problem: false },
};

/**
 * The one health rule, from the member state, the owner's progress health
 * and the console's degraded label: retired and retiring agents first, then
 * broken, needs repair, stalled (`progress.health` "wedged"), degraded
 * (`progress.health` "degraded", a `console_degraded` label or a degraded
 * state). The team runtime cannot judge a busy member's health and reports
 * it `unknown`: a working agent then reads Working (never "Unknown"), and
 * only an idle one reads Not observed, as does a record the console holds
 * no observation of. Everything else is healthy.
 */
export function agentHealth(agent: AgentStatusFields, options: AgentWorkingOptions = {}): AgentHealth {
  return healthInState(agent, agentStateWord(agent), options);
}

/** The roster needs both rules for every member, including offscreen rows.
 * Normalize the member state once and reuse the working result for unknown health. */
export function agentHealthAndWorking(agent: AgentStatusFields, options: AgentWorkingOptions = {}) {
  const state = agentStateWord(agent);
  const working = workingInState(agent, state, options);
  return { health: healthInState(agent, state, options, working), working };
}

function healthInState(agent: AgentStatusFields, state: string, options: AgentWorkingOptions, working?: boolean): AgentHealth {
  if (state === "retiring") return HEALTH.retiring;
  if (RETIRED_STATES.has(state)) return HEALTH.retired;
  if (state === "broken") return HEALTH.broken;
  if (state === "needs_repair") return HEALTH.needs_repair;
  if (agent.progress?.health === "wedged") return HEALTH.stalled;
  if (
    agent.progress?.health === "degraded"
    || agent.labels?.console_degraded === "true"
    || state.includes("degrade")
  ) {
    return HEALTH.degraded;
  }
  if (agent.progress?.health === "unknown") {
    return (working ?? workingInState(agent, state, options)) ? HEALTH.working : HEALTH.unobserved;
  }
  if (agent.unobserved) return HEALTH.unobserved;
  return HEALTH.healthy;
}
