import { CONSOLE_RPC_METHODS } from "./contract";

/**
 * An agent's inbox (`meta/member_inbox`): what it was sent and has not
 * finished, as the gateway shows it to the person who asks. The answer has
 * five parts (queued, waiting, running, delivered, ended) and counts per
 * sender. It holds no content of any message and no total.
 *
 * Each part is in one of three states, and the reader keeps them apart: it
 * was read (its rows, which may be none), it was not read (with the cause),
 * or it is not shown to this person. A part whose form this console does
 * not know is a fourth state of the reader's own: it is never read as an
 * empty part.
 */

/** Whether `meta/capabilities` offers the read. */
export function memberInboxOffered(methods: readonly unknown[] | null | undefined): boolean {
  return Array.isArray(methods) && methods.includes(CONSOLE_RPC_METHODS.memberInbox);
}

/** A part of the answer. */
export type InboxPart<T> =
  | { state: "observed"; value: T }
  | { state: "not_observed"; cause: string }
  | { state: "hidden" }
  /** The gateway's part had a form this console does not know. */
  | { state: "unreadable" };

/** Who sent a row. */
export type InboxSender =
  /**
   * An agent of the inbox's own team, by its name there. `rowKey` is the key
   * the roster lists that agent under: absent while nobody has keyed the
   * sender (the name is then the key, as on a console of one team), null
   * for an agent the roster has no row of. A name is never looked up in the
   * roster by itself: another team can have an agent of the same name.
   */
  | { kind: "member"; agentIdentity: string; rowKey?: string | null }
  | { kind: "peer"; peerId: string; displayName: string | null }
  /** No peer sent it: a person's message, a flow step, an event or the system's own. */
  | { kind: "no_peer" }
  /** The record does not say, or says it in a form this console does not know. */
  | { kind: "not_known" };

/** An item in the agent's comms queue that its runtime has not taken yet. */
export interface InboxQueuedRow {
  from: InboxSender;
  /** message, request, response, ack or plain_event; any other word is shown as it is. */
  kind: string;
  interactionId: string | null;
  queuedAt: string | null;
}

/** An input the agent's runtime admitted: waiting, running or ended. */
export interface InboxInputRow {
  inputId: string;
  from: InboxSender;
  phase: string;
  admittedAt: string | null;
  updatedAt: string | null;
  admissionSequence: number | null;
  /** How an ended input ended (`outcome_type`), and why where the answer says. */
  outcome: string | null;
  outcomeReason: string | null;
}

/** An item the comms queue handed on and still keeps a row of. */
export interface InboxDeliveredRow {
  from: InboxSender;
  kind: string;
  interactionId: string | null;
  queuedAt: string | null;
  deliveredAt: string | null;
  /** Who answered it: the runtime (with its answer), the control consumer, or not known. */
  outcome: { by: "runtime"; answer: string } | { by: "control" } | { by: "not_known" };
  inputId: string | null;
}

/** One sender's counts. A count is a part: it may not have been read. */
export interface InboxSenderRow {
  from: InboxSender;
  queued: InboxPart<number>;
  waiting: InboxPart<number>;
  running: InboxPart<number>;
  deliveredKept: InboxPart<number>;
}

/** The answer as the details pane shows it. */
export interface MemberInbox {
  mobId: string;
  agentIdentity: string;
  /** False only when the answer says `complete`: any other word, a word
   * this console does not know included, reads as "may be incomplete". */
  complete: boolean;
  queued: InboxPart<InboxQueuedRow[]>;
  waiting: InboxPart<InboxInputRow[]>;
  running: InboxPart<InboxInputRow[]>;
  delivered: InboxPart<InboxDeliveredRow[]>;
  ended: InboxPart<InboxInputRow[]>;
  /** The senders seen in the parts that were read. The gateway leaves the
   * list out when none of queued, waiting and running was read: the reader
   * keeps that as "not read" and never as an empty list. The list is never
   * hidden as a whole. */
  senders: InboxPart<InboxSenderRow[]>;
}

/** The reader's own cause for a sender list the gateway left out. */
const SENDERS_LEFT_OUT = "senders_left_out";

function record(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : null;
}

function text(value: unknown): string | null {
  return typeof value === "string" && value.trim() ? value : null;
}

function count(value: unknown): number | null {
  return typeof value === "number" && Number.isInteger(value) && value >= 0 ? value : null;
}

/** A part of the answer, its value read by `read`. A value `read` refuses
 * makes the part unreadable: nothing of it is shown as read. */
function part<T>(value: unknown, read: (value: unknown) => T | null): InboxPart<T> {
  const fields = record(value);
  if (!fields) return { state: "unreadable" };
  if (fields.state === "observed") {
    const observed = read(fields.value);
    return observed === null ? { state: "unreadable" } : { state: "observed", value: observed };
  }
  if (fields.state === "not_observed") {
    // A cause the answer does not word is still a part that was not read.
    return { state: "not_observed", cause: text(fields.cause) ?? "not_read" };
  }
  if (fields.state === "hidden") return { state: "hidden" };
  return { state: "unreadable" };
}

/** A list whose every entry `row` reads; one entry it refuses refuses the list. */
function rows<T>(row: (value: unknown) => T | null): (value: unknown) => T[] | null {
  return (value) => {
    if (!Array.isArray(value)) return null;
    const read: T[] = [];
    for (const entry of value) {
      const one = row(entry);
      if (one === null) return null;
      read.push(one);
    }
    return read;
  };
}

function sender(value: unknown): InboxSender {
  const fields = record(value);
  if (fields?.kind === "member") {
    const agentIdentity = text(fields.agent_identity);
    if (agentIdentity) return { kind: "member", agentIdentity };
  }
  if (fields?.kind === "peer") {
    const peerId = text(fields.peer_id);
    if (peerId) return { kind: "peer", peerId, displayName: text(fields.display_name) };
  }
  if (fields?.kind === "no_peer") return { kind: "no_peer" };
  return { kind: "not_known" };
}

function queuedRow(value: unknown): InboxQueuedRow | null {
  const fields = record(value);
  const kind = text(fields?.kind);
  if (!fields || !kind) return null;
  return {
    from: sender(fields.from),
    kind,
    interactionId: text(fields.interaction_id),
    queuedAt: text(fields.queued_at),
  };
}

function inputRow(value: unknown): InboxInputRow | null {
  const fields = record(value);
  const inputId = text(fields?.input_id);
  const phase = text(fields?.phase);
  if (!fields || !inputId || !phase) return null;
  const outcome = record(fields.outcome);
  return {
    inputId,
    from: sender(fields.from),
    phase,
    admittedAt: text(fields.admitted_at),
    updatedAt: text(fields.updated_at),
    admissionSequence: count(fields.admission_sequence),
    outcome: text(outcome?.outcome_type),
    outcomeReason: text(outcome?.reason),
  };
}

function deliveredRow(value: unknown): InboxDeliveredRow | null {
  const fields = record(value);
  const kind = text(fields?.kind);
  if (!fields || !kind) return null;
  const outcome = record(fields.outcome);
  const answer = text(outcome?.answer);
  return {
    from: sender(fields.from),
    kind,
    interactionId: text(fields.interaction_id),
    queuedAt: text(fields.queued_at),
    deliveredAt: text(fields.delivered_at),
    outcome: outcome?.by === "runtime" && answer
      ? { by: "runtime", answer }
      : outcome?.by === "control"
        ? { by: "control" }
        : { by: "not_known" },
    inputId: text(fields.input_id),
  };
}

function senderRow(value: unknown): InboxSenderRow | null {
  const fields = record(value);
  if (!fields) return null;
  return {
    from: sender(fields.from),
    queued: part(fields.queued, count),
    waiting: part(fields.waiting, count),
    running: part(fields.running, count),
    deliveredKept: part(fields.delivered_kept, count),
  };
}

/** The sender list of an answer: a plain list where one of queued, waiting
 * and running was read, and no member at all where none was. */
function senderList(value: unknown): InboxPart<InboxSenderRow[]> {
  if (value === undefined) return { state: "not_observed", cause: SENDERS_LEFT_OUT };
  const read = rows(senderRow)(value);
  return read === null ? { state: "unreadable" } : { state: "observed", value: read };
}

/**
 * The answer of `meta/member_inbox`, or null when it is not one (it names
 * no agent). A part in a form this console does not know is kept as
 * unreadable, and the rest is read.
 */
export function parseMemberInbox(answer: unknown): MemberInbox | null {
  const fields = record(answer);
  const agentIdentity = text(fields?.agent_identity);
  if (!fields || !agentIdentity) return null;
  return {
    mobId: text(fields.mob_id) ?? "",
    agentIdentity,
    complete: fields.completeness === "complete",
    queued: part(fields.queued, rows(queuedRow)),
    waiting: part(fields.waiting, rows(inputRow)),
    running: part(fields.running, rows(inputRow)),
    delivered: part(fields.delivered, rows(deliveredRow)),
    ended: part(fields.ended, rows(inputRow)),
    senders: senderList(fields.senders),
  };
}

/**
 * `inbox` with each sender that is an agent keyed as the roster keys it.
 * The answer names such a sender by its name in the inbox's own team;
 * `keyOf` gives the roster's key of the agent of that name in that team, or
 * null where the roster has no row of it. Parts that were not read, hidden
 * or unreadable are kept as they are.
 */
export function inboxWithSenderKeys(inbox: MemberInbox, keyOf: (name: string) => string | null): MemberInbox {
  const keyed = (from: InboxSender): InboxSender =>
    from.kind === "member" ? { ...from, rowKey: keyOf(from.agentIdentity) } : from;
  const rowsKeyed = <T extends { from: InboxSender }>(part: InboxPart<T[]>): InboxPart<T[]> =>
    part.state === "observed" ? { state: "observed", value: part.value.map((row) => ({ ...row, from: keyed(row.from) })) } : part;
  return {
    ...inbox,
    queued: rowsKeyed(inbox.queued),
    waiting: rowsKeyed(inbox.waiting),
    running: rowsKeyed(inbox.running),
    delivered: rowsKeyed(inbox.delivered),
    ended: rowsKeyed(inbox.ended),
    senders: rowsKeyed(inbox.senders),
  };
}

const CAUSE_WORDS: Readonly<Record<string, string>> = {
  member_not_built: "the agent has not been started yet",
  no_comms_runtime: "the agent has no message queue here",
  comms_read_failed: "its message queue could not be read",
  no_runtime_adapter: "the agent's runtime is not attached here",
  runtime_read_failed: "its runtime could not be read",
  [SENDERS_LEFT_OUT]: "none of what is queued, waiting and running was read",
};

/** Why a part was not read, in words. A cause this console does not know
 * is given as the gateway spelled it. */
export function inboxCauseWords(cause: string): string {
  return CAUSE_WORDS[cause] ?? (cause === "not_read" ? "the gateway gave no cause" : cause.replace(/_/g, " "));
}
