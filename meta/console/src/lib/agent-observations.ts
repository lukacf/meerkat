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
  profile?: string;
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
  if (agent?.role && view.role && agent.role !== view.role) return null;
  const generation = view.continuity?.generation ?? view.generation;
  if (view.generation !== undefined && view.generation !== generation) return null;
  if (generation !== undefined && agent?.generation !== undefined && agent.generation !== generation) return null;
  for (const missing of [view.unobserved, agent?.unobserved]) {
    if (missing?.reason === "refresh_pending" || missing?.fields.some(field =>
      ["continuity", "session_id", "continuity.session_id", "generation", "agent_runtime_id",
        "continuity.generation", "continuity.agent_runtime_id", "role", "profile"].includes(field)
    )) return null;
  }
  return { identity, sessionId, profile: view.role || agent?.role };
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
  const pending = object(row.pending_switch_turn);
  const phase = text(object(pending?.phase)?.phase);
  return {
    baseline,
    effective,
    provider: text(row.session_provider) ?? "Unknown",
    turn: target(row.active_turn_override),
    operation: target(row.active_operation_override),
    pending: pendingSwitch(row.pending_switch_turn),
    pendingTarget: phase && ["requested", "validating", "pending_for_boundary", "awaiting_approval",
      "applying_finite_override", "applying_persistent_reconfigure"].includes(phase)
      ? text(pending?.target_model) : undefined,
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

/** Older family reads have a digest but no session. Reject contradictory
 * bindings on newer gateways, including a malformed optional binding. */
function matchingTools(
  record: AgentRecord | null, session: AgentSession, tools: AgentTools | null,
): tools is AgentTools {
  return !!record && !hasNoMember(record) && record.name === session.identity && !!tools && !tools.inconsistent
    && tools.agent === session.identity && !!tools.specDigest && tools.specDigest === record.specDigest
    && !!tools.profile && tools.profile === record.profile && (!session.profile || session.profile === record.profile)
    && (tools.sessionId === undefined || tools.sessionId === session.sessionId)
    && (tools.specRevision === undefined || (!!tools.specRevision && tools.specRevision === record.specRevision));
}

/** A yes means at least one tool in the family, never a verdict on every
 * listed name. */
export function familyUsability(
  record: AgentRecord | null, session: AgentSession, visible: SessionTools | null, tools: AgentTools | null,
): Array<{label: string; value: string}> {
  if (visible?.source !== "live" || !matchingTools(record, session, tools)) return [];
  const names = new Set(visible.names);
  return tools.units.filter(unit => unit.kind === "family").map(unit => {
    const label = toolUnitTitle(unit);
    const visibleFamily = unit.active.state === "on" && unit.tools.length > 0 &&
      unit.tools.every(name => names.has(name));
    const absentFamily = unit.active.state === "off" && unit.tools.length === 0 && unit.usable.state === "no";
    if (unit.active.source !== "live" || unit.active.asOfMs !== undefined || (!visibleFamily && !absentFamily)) {
      return { label, value: "Unknown" };
    }
    const reason = unit.usable.reason;
    const use = unit.usable.state === "yes" && !reason ? "Usable"
      : unit.usable.state === "no" ? "Not usable" : "Unknown";
    return { label, value: reason ? `${use} · ${toolReasonWords(reason)}` : use };
  });
}

export type ToolObservation = {
  name: string;
  state: "usable" | "blocked" | "absent" | "unknown";
  words: string;
};

/** A saved addition, a live name and a positive call verdict are three
 * different facts. An entry must agree with the independently read live
 * list and belong to this session and revision before we join them. */
export function addedToolObservations(
  record: AgentRecord | null, session: AgentSession, visible: SessionTools | null, tools: AgentTools | null,
): ToolObservation[] {
  if (!record || record.toolOverrides.state === "unreadable") return [];
  const added = record.toolOverrides.overrides.tools ?? [];
  const entries = new Map<string, ToolObservation>();
  if (added.length && visible?.source === "live" && matchingTools(record, session, tools)
      && tools.sessionId === session.sessionId && tools.specRevision !== undefined) {
    const names = new Set(visible.names);
    for (const unit of tools.units) {
      if (unit.kind !== "family" || unit.entriesUnreadable || unit.active.source !== "live"
          || unit.active.asOfMs !== undefined) continue;
      const reached = new Set(unit.tools);
      for (const { name, stored, live } of unit.entries) {
        if (stored !== "add" || !live || live.reached !== reached.has(name) || (!live.reached && names.has(name))) continue;
        const why = live.reason ? ` · ${toolReasonWords(live.reason)}` : "";
        if (!live.reached) entries.set(name, { name, state: "absent", words: `Not visible now${why}` });
        // A deferred tool may be in the session catalogue without appearing
        // in the current list. Don't turn that difference into a grant.
        else if (!names.has(name)) entries.set(name, { name, state: "unknown", words: "In catalog · visibility unknown" });
        else if (live.usable === "yes" && !live.reason) entries.set(name, { name, state: "usable", words: "Usable" });
        else if (live.usable === "no") entries.set(name, { name, state: "blocked", words: `Not usable${why}` });
        else entries.set(name, { name, state: "unknown", words: "Visible · use unknown" });
      }
    }
  }
  return added.map(name => entries.get(name) ?? { name, state: "unknown", words: "Unknown" });
}
