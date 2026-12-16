import { memberNameInMob } from "../../../packages/console-core/src/member-ref";
import { isConsoleMobNotLoaded } from "../../../packages/console-core/src/mob-door";
import type { ConsoleAgent } from "../types";
import {
  agentIdentityControls, answeredRefusalOf, canonicalJson, hasNoMember, presentationGroupOf, readRefusalSentence, refusalSentence,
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

export interface TeamSettings {
  group?: string;
  clearGroup?: boolean;
  context?: string;
  profile?: string;
  runtimeMode?: "" | "turn_driven" | "autonomous_host";
}

export interface TeamSet {
  instructions?: string[];
  presentation_group?: string;
  clear_presentation_group?: true;
  context?: Record<string, unknown>;
  profile?: string;
  runtime_mode_override?: string;
}

type TeamUpdate = { name: string; expected_spec_digest: string; set: TeamSet };
type Proposed = { record: AgentRecord; request: TeamUpdate; plan: "allow" | "notify" | "require_approval" };

export type TeamReview = TeamTarget & (
  | { kind: "blocked"; reason: string }
  | { kind: "same"; record: AgentRecord }
  | ({ kind: "deferred" } & Proposed)
  | ({ kind: "ready" } & Proposed)
);

function controls(value: string) {
  return /\p{Cc}/u.test(value);
}

/** Leave unspecified fields out. In particular, an empty text box must
 * never erase instructions, clear a group or replace an existing context. */
export function teamProposal(text: string, settings: TeamSettings): { set: TeamSet } | { error: string } {
  const set: TeamSet = {};
  if (text.trim()) set.instructions = [text];
  const group = presentationGroupOf(settings.group);
  if (group && (settings.clearGroup || controls(group))) return { error: "Enter a single display group or clear it." };
  if (group) set.presentation_group = group;
  if (settings.clearGroup) set.clear_presentation_group = true;
  if (settings.context?.trim()) {
    try {
      const context = JSON.parse(settings.context, (_, value) => {
        if (typeof value === "number" && (!Number.isFinite(value) || (Number.isInteger(value) && !Number.isSafeInteger(value)))) {
          throw new Error("Unrepresentable number");
        }
        return value;
      });
      if (!context || typeof context !== "object" || Array.isArray(context)) return { error: "Use a JSON object for the context." };
      set.context = context;
    } catch {
      return { error: "Enter valid JSON with finite numbers and safe integers." };
    }
  }
  const profile = settings.profile?.trim();
  if (profile && controls(profile)) return { error: "Enter a single profile name." };
  if (profile) set.profile = profile;
  if (settings.runtimeMode) set.runtime_mode_override = settings.runtimeMode;
  return { set };
}

function difference(record: AgentRecord, proposed: TeamSet): TeamSet {
  const set = { ...proposed };
  if (canonicalJson(set.instructions) === canonicalJson(record.instructions)) delete set.instructions;
  if (set.presentation_group === record.presentationGroup) delete set.presentation_group;
  if (!record.presentationGroup) delete set.clear_presentation_group;
  if (canonicalJson(set.context) === canonicalJson(record.context)) delete set.context;
  if (set.profile === record.profile) delete set.profile;
  if (set.runtime_mode_override === record.runtimeMode) delete set.runtime_mode_override;
  return set;
}

export function matchesTeamSet(record: AgentRecord, set: TeamSet) {
  return Object.keys(difference(record, set)).length === 0;
}

function disruptive(set: TeamSet) {
  return set.profile !== undefined || set.runtime_mode_override !== undefined;
}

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

// Each plan names the member and digest just read. Never send a subset of
// an update that would move the member to another profile or runtime mode.
export async function previewTeamChange(
  target: TeamTarget, text: string, team: TeamApi, current: () => boolean, settings: TeamSettings = {},
): Promise<TeamReview> {
  const blocked = (reason: string): TeamReview => ({ ...target, kind: "blocked", reason });
  const proposal = teamProposal(text, settings);
  if ("error" in proposal) return blocked(proposal.error);
  if (!Object.keys(proposal.set).length) return blocked("Enter at least one change.");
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
  const set = difference(record, proposal.set);
  if (!Object.keys(set).length) return { ...target, kind: "same", record };
  const request = { name: target.name, expected_spec_digest: record.specDigest, set };
  try {
    const result = await team.plan("update", request);
    if (!current()) return blocked(CHANGED);
    if (result.kind === "refused") return blocked(refusalSentence(result.refusal));
    const plan = result.kind === "plan" ? result.plan.outcome : null;
    if (plan === "allow" || plan === "notify" || plan === "require_approval") {
      return { ...target, kind: disruptive(set) ? "deferred" : "ready", record, request, plan };
    }
  } catch {
    // A failed or unknown preview never authorizes a write.
  }
  return blocked("The gateway did not provide a usable preview.");
}

/** Re-read for staleness only. The reviewed payload and its digest are never
 * rebuilt. A lost answer is reported with its request id and never retried. */
export async function applyTeamChange(
  review: Extract<TeamReview, { kind: "ready" }>,
  api: IdentityChangesApi, current: () => boolean,
): Promise<TeamResult> {
  const team = api.team;
  const blocked = (reason: string): TeamResult => ({ kind: "blocked", reason });
  if (!team || !current() || disruptive(review.request.set)) return blocked(CHANGED);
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
    || latest.presentationGroup !== review.record.presentationGroup || latest.profile !== review.record.profile
    || latest.runtimeMode !== review.record.runtimeMode || canonicalJson(latest.context) !== canonicalJson(review.record.context)
    || canonicalJson(latest.instructions) !== canonicalJson(review.record.instructions)) {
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
