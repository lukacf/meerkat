// The two session reads name their subject. A record can describe a different
// model and a tool family can be visible without being callable.
import type { IdentityInspectViewState } from "@console-core";
import type { ConsoleAgent } from "../types";
import { toolReasonWords, toolUnitTitle, type AgentTools } from "./agent-tools";
import { hasNoMember, type AgentRecord } from "./identity-changes";

type Raw = Record<string, unknown>;

function object(value: unknown): Raw | undefined {
  return value && typeof value === "object" && !Array.isArray(value) ? value as Raw : undefined;
}

function text(value: unknown): string | undefined {
  return typeof value === "string" && value && value.trim() === value ? value : undefined;
}

export interface AgentSession {
  identity: string;
  sessionId: string;
}

/** Require a current inspection. A roster, where present, can contradict
 * that binding but never supplies a missing session on its own. */
export function inspectedSession(
  identity: string, view: IdentityInspectViewState, agent?: ConsoleAgent,
): AgentSession | null {
  const sessionId = text(view.continuity?.session_id);
  if (!sessionId || !text(identity) || view.identity !== identity || view.session_repair) return null;
  if (agent && (agent.identity || agent.member_id) !== identity) return null;
  if (agent?.session_id !== undefined && agent.session_id !== sessionId) return null;
  const generation = view.continuity?.generation ?? view.generation;
  if (view.generation !== undefined && view.generation !== generation) return null;
  if (generation !== undefined && agent?.generation !== undefined && agent.generation !== generation) return null;
  for (const missing of [view.unobserved, agent?.unobserved]) {
    if (missing?.reason === "refresh_pending" || missing?.fields.some(field =>
      ["continuity", "session_id", "continuity.session_id", "generation", "agent_runtime_id"].includes(field)
    )) return null;
  }
  return { identity, sessionId };
}

function matching(raw: unknown, session: AgentSession): Raw | undefined {
  const row = object(raw);
  return row?.identity === session.identity && row.session_id === session.sessionId ? row : undefined;
}

function target(raw: unknown): string {
  return raw === undefined ? "None" : text(object(raw)?.target_model) ?? "Unknown";
}

function pendingSwitch(raw: unknown): string {
  const change = object(raw);
  const model = target(raw);
  if (!change || !text(change.target_model)) return model;
  const phase = text(object(change.phase)?.phase)?.replaceAll("_", " ");
  const duration = object(change.duration);
  const finite = object(duration?.duration);
  const length = duration?.duration_type === "until_changed" ? "until changed"
    : duration?.duration_type !== "finite" ? undefined
    : finite?.duration === "one_turn" ? "one turn"
    : finite?.duration === "turns" && typeof finite.turns === "number" && Number.isSafeInteger(finite.turns) && finite.turns > 0
      ? `${finite.turns} turns` : undefined;
  return [model, phase, length].filter(Boolean).join(" · ");
}

export function sessionModels(raw: unknown, session: AgentSession) {
  const row = matching(raw, session);
  const baseline = text(row?.baseline_model);
  const effective = text(row?.effective_model);
  if (!row || !baseline || !effective) return null;
  return {
    baseline,
    effective,
    provider: text(row.session_provider) ?? "Unknown",
    turn: target(row.active_turn_override),
    operation: target(row.active_operation_override),
    pending: pendingSwitch(row.pending_switch_turn),
  };
}

export type SessionTools =
  | { source: "live"; names: string[] }
  | { source: "recorded"; names: string[]; revision?: number; publishedAt?: number }
  | { source: "no_build_recorded" };

export function sessionTools(raw: unknown, session: AgentSession): SessionTools | null {
  const row = matching(raw, session);
  if (!row || !Array.isArray(row.tools) || !row.tools.every(name => text(name))) return null;
  const names = row.tools as string[];
  if (new Set(names).size !== names.length) return null;
  if (row.tools_source === "recorded") {
    const { record_revision: revision, published_at_ms: publishedAt } = row;
    return {
      source: "recorded", names,
      revision: typeof revision === "number" && Number.isSafeInteger(revision) && revision >= 0 ? revision : undefined,
      publishedAt: typeof publishedAt === "number" && Number.isSafeInteger(publishedAt) && publishedAt >= 0 && publishedAt <= 8.64e15
        ? publishedAt : undefined,
    };
  }
  if (row.tools_source === "no_build_recorded" && !names.length) return { source: "no_build_recorded" };
  if (row.tools_source !== "live" || row.record_revision !== undefined || row.published_at_ms !== undefined) return null;
  return { source: "live", names };
}

/** identity/tools has a digest but no session. Only report use for live
 * families observed alongside this session's visible tools. A yes means at
 * least one tool in the family, never a verdict on every listed name. */
export function familyUsability(
  record: AgentRecord | null, session: AgentSession, visible: SessionTools | null, tools: AgentTools | null,
): Array<{label: string; value: string}> {
  if (visible?.source !== "live" || !record || hasNoMember(record) || record.name !== session.identity || !tools || tools.inconsistent
      || tools.agent !== session.identity || !tools.specDigest || tools.specDigest !== record.specDigest
      || !tools.profile || tools.profile !== record.profile) return [];
  const names = new Set(visible.names);
  return tools.units.filter(unit => unit.kind === "family").map(unit => {
    const label = toolUnitTitle(unit);
    const visibleFamily = unit.active.state === "on" && unit.tools.length > 0 &&
      unit.tools.every(name => names.has(name));
    const absentFamily = unit.active.state === "off" && unit.tools.length === 0 && unit.usable.state === "no";
    if (unit.active.source !== "live" || (!visibleFamily && !absentFamily)) return { label, value: "Unknown" };
    const reason = unit.usable.reason;
    const use = unit.usable.state === "yes" && !reason ? "Usable"
      : unit.usable.state === "no" ? "Not usable" : "Unknown";
    return { label, value: reason ? `${use} · ${toolReasonWords(reason)}` : use };
  });
}
