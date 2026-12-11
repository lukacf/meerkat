/**
 * Meerkat member-kickoff status notices: a typed comms notice whose intent is
 * `mob.kickoff_<phase>`. Current meerkat sends them as one-way `lifecycle`
 * notices (#1608); older sessions keep the `request` form. Both carry the
 * member in their typed payload and model-facing routing text as content,
 * which is never shown.
 *
 * A notice is a wired peer's copy of a kickoff. The member's own record of it
 * is a frame of its own ({@link MEMBER_KICKOFF_FRAME_KIND}), which a gateway
 * writes under the member's name whether or not any peer was told.
 */
export const MEMBER_KICKOFF_PHASES = [
  "pending",
  "starting",
  "started",
  "callback_pending",
  "failed",
  "cancelled",
] as const;

export type MemberKickoffPhase = (typeof MEMBER_KICKOFF_PHASES)[number];

export interface MemberKickoffNotice {
  phase: MemberKickoffPhase;
  /** The member being kicked off: the typed payload's `peer`, else the sender. */
  member: string;
  role?: string;
  /** The sending member's comms peer id. */
  peerIdentity?: string;
}

const PHASE_LABELS: Record<MemberKickoffPhase, string> = {
  pending: "Pending",
  starting: "Starting",
  started: "Started",
  callback_pending: "Waiting for callback",
  failed: "Failed",
  cancelled: "Cancelled",
};

export function memberKickoffPhaseLabel(phase: MemberKickoffPhase): string {
  return PHASE_LABELS[phase];
}

const text = (value: unknown): string => (typeof value === "string" ? value.trim() : "");
const record = (value: unknown): Record<string, unknown> =>
  value && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : {};

/** The typed kickoff status a comms notice block carries, or null for any other block. */
export function memberKickoffNotice(block: Record<string, unknown>): MemberKickoffNotice | null {
  if (block.type !== "comms" || (block.kind !== "lifecycle" && block.kind !== "request")) return null;
  const match = /^mob\.kickoff_([a-z_]+)$/.exec(text(block.intent));
  const phase = match?.[1] as MemberKickoffPhase | undefined;
  if (!phase || !(MEMBER_KICKOFF_PHASES as readonly string[]).includes(phase)) return null;
  const payload = record(block.payload);
  const peer = record(block.peer);
  const displayName = text(peer.display_name);
  const member = text(payload.peer) || displayName.split("/").pop() || text(peer.id) || "member";
  const role = text(payload.role);
  const peerIdentity = text(peer.id);
  return {
    phase,
    member,
    ...(role ? { role } : {}),
    ...(peerIdentity ? { peerIdentity } : {}),
  };
}

/**
 * The frame kind of a member's own kickoff record: one frame for each phase
 * the member's mob recorded, under the member's identity. Its payload names
 * the `phase`, the `error` of a failed kickoff and the member's `role`.
 */
export const MEMBER_KICKOFF_FRAME_KIND = "member_kickoff_updated";

export interface MemberKickoffRecord {
  phase: MemberKickoffPhase;
  /** Why the kickoff failed, where the record says. */
  error?: string;
  role?: string;
}

/**
 * The kickoff record a frame of {@link MEMBER_KICKOFF_FRAME_KIND} carries, or
 * null for a payload whose phase is none this console names: such a frame is
 * read as any kind the console has no words for.
 */
export function memberKickoffRecord(data: unknown): MemberKickoffRecord | null {
  const payload = record(data);
  const phase = text(payload.phase) as MemberKickoffPhase;
  if (!(MEMBER_KICKOFF_PHASES as readonly string[]).includes(phase)) return null;
  const error = text(payload.error);
  const role = text(payload.role);
  return {
    phase,
    ...(error ? { error } : {}),
    ...(role ? { role } : {}),
  };
}
