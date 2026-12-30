// The saved spec counts all changes. The instruction slot has its own
// revision counter. Only the gateway can attest which text the slot covers.
import type { ConsoleAgent } from "../types";
import type { AgentOutcome, AgentRecord } from "./identity-changes";
import { memberNameInMob } from "../../../packages/console-core/src/member-ref";

export interface InstructionObservation {
  state: "effective" | "pending" | "blocked";
  reason?: string;
  revision: number;
  recorded?: number;
  effective?: number;
}

const revision = (value: unknown): value is number =>
  typeof value === "number" && Number.isSafeInteger(value) && value > 0;

export function matchesRecord(record: AgentRecord, agent: ConsoleAgent, expected: AgentRecord | AgentOutcome): boolean {
  const identity = agent.identity || agent.member_id;
  return Boolean(identity) && !record.archived && record.name === identity &&
    (expected.name === identity || expected.name === memberNameInMob(identity, agent.mob_id)) &&
    revision(expected.specRevision) && expected.specRevision === record.specRevision &&
    Boolean(record.specDigest) && expected.specDigest === record.specDigest;
}

export function instructionObservation(record: AgentRecord, agent: ConsoleAgent): InstructionObservation | undefined {
  const raw = record.instructionStatus;
  if (!raw || typeof raw !== "object" || Array.isArray(raw) || !matchesRecord(record, agent, record) ||
      !agent.mob_id || !agent.session_id || agent.unobserved ||
      !["live", "dormant"].includes(record.readiness)) return;
  const s = raw as Record<string, unknown>;
  if (s.mob_id !== agent.mob_id || s.session_id !== agent.session_id ||
      s.identity !== memberNameInMob(record.name, agent.mob_id) ||
      s.spec_digest !== record.specDigest || s.spec_revision !== record.specRevision ||
      !revision(s.revision)) return;
  const { state, reason, recorded_revision: recorded, effective_revision: effective } = s;
  if (state !== "effective" && state !== "pending" && state !== "blocked") return;
  if (state !== "effective" && (typeof reason !== "string" || !reason.trim())) return;
  if ((state === "effective") !== (effective === s.revision) ||
      (recorded !== undefined && (!revision(recorded) || recorded > s.revision)) ||
      (effective !== undefined && (!revision(effective) || effective > s.revision))) return;
  return {
    state, revision: s.revision,
    ...(state !== "effective" && typeof reason === "string" ? { reason } : {}),
    ...(revision(recorded) ? { recorded } : {}),
    ...(revision(effective) ? { effective } : {}),
  };
}
