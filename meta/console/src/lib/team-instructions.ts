import { memberNameInMob } from "../../../packages/console-core/src/member-ref";
import { isConsoleMobNotLoaded } from "../../../packages/console-core/src/mob-door";
import type { ConsoleAgent } from "../types";
import {
  agentIdentityControls, answeredRefusalOf, hasNoMember, readRefusalSentence, refusalSentence,
  type AgentOutcome, type AgentRecord,
} from "./identity-changes";
import type { IdentityChangesApi } from "./use-identity-changes";

type TeamApi = NonNullable<IdentityChangesApi["team"]>;

/** Keep the roster's full key for every call, including hosted team members.
 * A duplicate key cannot safely address either row. */
export function editableTeam(agents: readonly ConsoleAgent[], api: IdentityChangesApi): Map<string, ConsoleAgent> {
  const choices = new Map<string, ConsoleAgent>();
  if (!api.team || !api.flags.available || !api.flags.canChange) return choices;
  const seen = new Set<string>();
  for (const agent of agents) {
    const name = agent.identity || agent.member_id;
    if (!name || seen.has(name)) {
      choices.delete(name);
      continue;
    }
    seen.add(name);
    if (agentIdentityControls(api.flags, agent.affordances).edit) choices.set(name, agent);
  }
  return choices;
}

export interface TeamTarget {
  name: string;
  original: ConsoleAgent;
  originalWork?: string[];
}

export function targetChanged(target: TeamTarget, agent: ConsoleAgent | undefined, team?: TeamApi): boolean {
  const { original, originalWork } = target;
  if (!team || !agent || agent.identity !== original.identity || agent.mob_id !== original.mob_id
    || agent.member_id !== original.member_id || agent.agent_id !== original.agent_id
    || agent.session_id !== original.session_id || agent.generation !== original.generation) return true;
  const current = team.workIds(target.name);
  return JSON.stringify(current?.slice().sort()) !== JSON.stringify(originalWork?.slice().sort());
}

type InstructionUpdate = { name: string; expected_spec_digest: string; set: { instructions: string[] } };

export type TeamReview = TeamTarget & (
  | { kind: "blocked"; reason: string }
  | { kind: "same"; record: AgentRecord }
  | { kind: "ready"; record: AgentRecord; request: InstructionUpdate; plan: "allow" | "notify" | "require_approval" }
);

export type TeamResult =
  | { kind: "skipped" }
  | { kind: "blocked"; reason: string }
  | { kind: "unknown"; requestId: string }
  | { kind: "held"; requestId: string; decisionId: string }
  | { kind: "saved"; saved: AgentOutcome; preparing?: true };

export const CHANGED = "The member, session or work changed. Preview again before applying.";

function readIssue(error: unknown): string {
  if (isConsoleMobNotLoaded(error)) return "This team is not loaded. Nothing was requested.";
  const refusal = answeredRefusalOf(error);
  return refusal ? readRefusalSentence(refusal) : "The current record could not be read.";
}

function unavailable(record: AgentRecord, name: string): string | null {
  if (record.name !== name || !record.specDigest || hasNoMember(record)) return "No current member record could be confirmed.";
  if (!Array.isArray(record.instructions) || !record.instructions.every((section) => typeof section === "string")) {
    return "The current instructions could not be read.";
  }
  if (record.openOperations.length) return "An earlier request is open. Check it before previewing again.";
  return null;
}

/** Plan one replacement. Grouping, tools, labels and other settings stay
 * out of this request even when the agent has no explicit value for them. */
export async function previewInstructions(
  target: TeamTarget, text: string, team: TeamApi, current: () => boolean,
): Promise<TeamReview> {
  const blocked = (reason: string): TeamReview => ({ ...target, kind: "blocked", reason });
  if (!text.trim()) return blocked("Enter replacement instructions.");
  if (!current()) return blocked(CHANGED);
  let record: AgentRecord;
  try {
    record = await team.loadRecord(target.name);
  } catch (error) {
    return blocked(readIssue(error));
  }
  if (!current()) return blocked(CHANGED);
  const issue = unavailable(record, target.name);
  if (issue) return blocked(issue);
  if (record.instructions.length === 1 && record.instructions[0] === text) return { ...target, kind: "same", record };
  const request = { name: target.name, expected_spec_digest: record.specDigest, set: { instructions: [text] } };
  try {
    const result = await team.plan("update", request);
    if (!current()) return blocked(CHANGED);
    if (result.kind === "refused") return blocked(refusalSentence(result.refusal));
    const plan = result.kind === "plan" ? result.plan.outcome : null;
    if (plan === "allow" || plan === "notify" || plan === "require_approval") {
      return { ...target, kind: "ready", record, request, plan };
    }
  } catch {
    // A failed or unknown preview never authorizes a write.
  }
  return blocked("The gateway did not provide a usable preview.");
}

/** Re-read for staleness only. The reviewed payload and its digest are never
 * rebuilt. A lost answer is reported with its request id and never retried. */
export async function applyInstructions(
  review: Extract<TeamReview, { kind: "ready" }>,
  api: IdentityChangesApi, current: () => boolean,
): Promise<TeamResult> {
  const team = api.team;
  const blocked = (reason: string): TeamResult => ({ kind: "blocked", reason });
  if (!team || !current()) return blocked(CHANGED);
  let latest: AgentRecord;
  try {
    latest = await team.loadRecord(review.name);
  } catch (error) {
    return blocked(readIssue(error));
  }
  if (!current()) return blocked(CHANGED);
  const issue = unavailable(latest, review.name);
  if (issue) return blocked(issue);
  if (latest.specDigest !== review.request.expected_spec_digest || latest.specRevision !== review.record.specRevision
    || JSON.stringify(latest.instructions) !== JSON.stringify(review.record.instructions)) {
    return blocked("The saved record changed. Preview the new revision before applying.");
  }
  const requestId = api.mintRequestId();
  const unknown = { kind: "unknown", requestId } as const;
  try {
    const result = await team.change("update", review.request, requestId, review.name);
    if (result.kind === "failed") return unknown;
    if (result.kind === "refused") return blocked(refusalSentence(result.refusal));
    const outcome = result.outcome;
    if (outcome.outcome === "refused") return blocked(refusalSentence(outcome.refusal));
    if (outcome.outcome === "pending_decision") return { kind: "held", requestId, decisionId: outcome.decisionId };
    if (outcome.outcome === "unknown" || outcome.agents.length !== 1) return unknown;
    const saved = outcome.agents[0];
    if (saved.name !== review.name && saved.name !== memberNameInMob(review.name, review.original.mob_id)) return unknown;
    if (saved.state !== "committed" && saved.state !== "pending_preparation") return unknown;
    const preparing = outcome.outcome === "pending_preparation" || saved.state === "pending_preparation";
    return { kind: "saved", saved: { ...saved, name: review.name }, ...(preparing ? { preparing: true } : {}) };
  } catch (error) {
    return isConsoleMobNotLoaded(error) ? blocked(readIssue(error)) : unknown;
  }
}
