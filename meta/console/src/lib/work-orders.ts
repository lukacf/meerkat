// Work orders as the console reads and writes them: an offer of work from
// one party to another, what its acceptor does with it (accept, decline,
// close with evidence), and what its offerer may do (withdraw). The console
// owns no meaning here. What an order is, how it stands and whether an
// input is taken are answers of the gateway's order doors
// (`meta/workgraph/orders/*`), and the console says each in words.
//
// These rules hold everywhere in this file.
//
// A read is made for its reader: the gateway answers a caller about its own
// orders and nobody else's. Which side of an order the caller is on is the
// question that was asked (the orders offered TO me, the orders offered BY
// me), never something worked out from the names in an answer. A member the
// read does not carry is not shown, and nothing is filled in for it.
//
// Every value of the wire is a token. A token this console does not know
// (a state, a standing, a refusal) is kept, said as not known or in the one
// plain sentence, and offers nothing. No text of an answer is ever parsed
// for meaning: a refusal is told by its code and its typed members.
//
// An action is offered only where everything says so: the side asked for,
// the order's state and standing as they were read, and the door (the
// console is not read-only). A request
// names the version of the order that was SHOWN, never one read at the
// click, and carries the key of its act: the same act with the same content
// sent again (after an answer that was lost) carries the same key, so it
// changes nothing twice. A changed draft is another act, with a key of its
// own. The keys live with the page: a reload of the page drops them, and an
// offer sent again after a reload is a new offer (the lists, read first,
// show whether the earlier one was taken).
//
// What the console says of an answer is what the answer says. "Nothing was
// changed" is said only where the door's answer says so; where the console
// cannot tell, it says that it cannot.

import type { NoticeTone } from "./identity-changes";

type Raw = Record<string, unknown>;

function rawOf(value: unknown): Raw | null {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? value as Raw : null;
}

function textOf(value: unknown): string | undefined {
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

function wholeOf(value: unknown): number | undefined {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : undefined;
}

/** An instant of the wire (RFC 3339 text) in milliseconds; undefined for
 * anything that is no instant. */
function instantOf(value: unknown): number | undefined {
  const text = textOf(value);
  if (!text) return undefined;
  const ms = Date.parse(text);
  return Number.isFinite(ms) ? ms : undefined;
}

/** The words of `table` for `key`, where the table has that key itself. */
function wordsOf<T>(table: Readonly<Record<string, T>>, key: string): T | undefined {
  return Object.hasOwn(table, key) ? table[key] : undefined;
}

// ---------------------------------------------------------------------------
// The read
// ---------------------------------------------------------------------------

/** Which side of its orders the caller asked about. It is the question's,
 * never the answer's. */
export type WorkOrderSide = "offerer" | "acceptor";

/** A party of an order as the read carries it. */
export type WorkOrderParty =
  /** An owner of this team's own work: a member, or a person. `seated`
   * says that the read carries a seat for it (a member's, pinned when the
   * order was written); the seat itself is not kept, nothing is named by it. */
  | { kind: "local"; ownerKind: string; ownerId: string; seated?: true }
  /** The other side of a declared exchange with another team. */
  | { kind: "counterpart"; exchange: string }
  /** A party in a shape this console does not know. */
  | { kind: "not_known" };

/** What an order is about, as the read carries it. */
export type WorkOrderSubject =
  /** An item of the team's work, at the revision the order names. */
  | { kind: "item"; itemId: string; itemRevision?: number }
  /** An item the acceptance will create. */
  | { kind: "proposed"; title: string; description?: string }
  | { kind: "not_known" };

/** The terms an offer states. Each is there only where the read carries it. */
export interface WorkOrderTerms {
  /** When the offer runs out. */
  offerExpiresAtMs?: number;
  /** The lease the acceptor's claim gets at acceptance, in seconds. */
  holderLeaseSeconds?: number;
  /** The offerer's free text for the acceptor. */
  note?: string;
}

/** How an order was closed. */
export interface WorkOrderClosure {
  /** `completed`, `failed`, `cancelled` or `handed_over`; another token is kept. */
  outcome: string;
  /** How many pieces of evidence the closure names. */
  evidence: number;
  /** Optional holder-authored text, not an instruction or independent evidence. */
  result?: string;
}

const DELIVERY_LINES = {
  carried: "The other team has received the offer.",
  not_yet: "The other team has not received the offer yet. Check this order again instead of sending another offer.",
  not_known: "The host cannot tell whether the other team has received the offer.",
} as const;

type WorkOrderDelivery = keyof typeof DELIVERY_LINES | { unknown: string };

function deliveryOf(value: unknown): WorkOrderDelivery | undefined {
  if (typeof value !== "string" || !value) return undefined;
  switch (value) {
    case "carried": case "not_yet": case "not_known": return value;
    default: return { unknown: value };
  }
}

/** One order as its reader may have it. */
export interface WorkOrderRead {
  id: string;
  /** The order's version: what a later input states that it read. */
  version: number;
  /** `transfer` (an item handed over whole) or `assign` (new work asked
   * for); another token is kept. */
  kind: string;
  offerer: WorkOrderParty;
  acceptor: WorkOrderParty;
  subject: WorkOrderSubject;
  terms: WorkOrderTerms;
  /** The stored state: `offered`, `accepted`, `declined`, `withdrawn`,
   * `superseded`, `expired`, `closed`, `lapsed`, `severed`. */
  state: string;
  /** How the order stood when it was read: `current`, or one of the ways a
   * read finds an order that no input has caught up with yet. */
  standing: string;
  closure?: WorkOrderClosure;
  /** The host's answer for this reader, if given. Absence says nothing about delivery. */
  carried?: WorkOrderDelivery;
  /** Why the host ended a severed order, as the decision that severed it
   * names it: `party_seat_ended`, `exchange_withdrawn`; another token is
   * kept. There only on a severed order whose severing decision names one. */
  severCause?: string;
  /** The reason code the decision that declined a declined order states:
   * `offer_expired` where whoever declined gave the offer's run-out time as
   * the reason; another token is kept. There only where that decision
   * states one. */
  declineReason?: string;
  createdAtMs?: number;
  updatedAtMs?: number;
  terminalAtMs?: number;
}

/** The decision of an order's own record that the input `input` made; the
 * last such where the record holds more than one, none where it holds none
 * or is no list. */
function decisionBy(decisions: unknown, input: string): Raw | null {
  if (!Array.isArray(decisions)) return null;
  for (let at = decisions.length - 1; at >= 0; at -= 1) {
    const decision = rawOf(decisions[at]);
    if (decision?.input === input) return decision;
  }
  return null;
}

function partyOf(value: unknown): WorkOrderParty {
  const raw = rawOf(value);
  if (raw?.kind === "local") {
    const key = rawOf(raw.key);
    const ownerKind = textOf(key?.kind);
    const ownerId = textOf(key?.id);
    if (ownerKind && ownerId) return { kind: "local", ownerKind, ownerId, ...(rawOf(raw.seat) ? { seated: true as const } : {}) };
  }
  if (raw?.kind === "counterpart") {
    const exchange = textOf(raw.exchange);
    if (exchange) return { kind: "counterpart", exchange };
  }
  return { kind: "not_known" };
}

function subjectOf(value: unknown): WorkOrderSubject {
  const raw = rawOf(value);
  const item = rawOf(raw?.item);
  const itemId = textOf(item?.item_id);
  if (itemId) {
    const itemRevision = wholeOf(item?.item_revision);
    return { kind: "item", itemId, ...(itemRevision !== undefined ? { itemRevision } : {}) };
  }
  const proposed = rawOf(raw?.proposed);
  const title = textOf(proposed?.title);
  if (title) {
    const description = textOf(proposed?.description);
    return { kind: "proposed", title, ...(description ? { description } : {}) };
  }
  return { kind: "not_known" };
}

function termsOf(value: unknown): WorkOrderTerms {
  const raw = rawOf(value);
  const offerExpiresAtMs = instantOf(raw?.offer_expires_at);
  const holderLeaseSeconds = wholeOf(raw?.holder_lease_seconds);
  const note = textOf(raw?.note);
  return {
    ...(offerExpiresAtMs !== undefined ? { offerExpiresAtMs } : {}),
    ...(holderLeaseSeconds !== undefined ? { holderLeaseSeconds } : {}),
    ...(note ? { note } : {}),
  };
}

/**
 * One order of the gateway's read. Null for an answer that is no order: one
 * without an id, a version, a state or a standing. Those four are what
 * every row and every request rests on, and none is assumed.
 */
export function parseWorkOrderRead(value: unknown): WorkOrderRead | null {
  const raw = rawOf(value);
  const id = textOf(raw?.id);
  const version = wholeOf(raw?.version);
  const state = textOf(raw?.state);
  const standing = textOf(raw?.standing);
  if (!raw || !id || version === undefined || !state || !standing) return null;
  const closure = rawOf(raw.closure);
  const outcome = textOf(closure?.outcome);
  const result = state === "closed" && outcome === "completed" ? textOf(closure?.result) : undefined;
  const carried = state === "offered" ? deliveryOf(raw.carried) : undefined;
  const createdAtMs = instantOf(raw.created_at);
  const updatedAtMs = instantOf(raw.updated_at);
  const terminalAtMs = instantOf(raw.terminal_at);
  // A cause and a reason are read from the decision that made the state the
  // order is in, and for that state only.
  const severCause = state === "severed" ? textOf(decisionBy(raw.decisions, "sever")?.sever_cause) : undefined;
  const declineReason = state === "declined" ? textOf(rawOf(decisionBy(raw.decisions, "decline")?.reason)?.code) : undefined;
  return {
    id,
    version,
    kind: textOf(raw.kind) ?? "not_known",
    offerer: partyOf(raw.offerer),
    acceptor: partyOf(raw.acceptor),
    subject: subjectOf(raw.subject),
    terms: termsOf(raw.terms),
    state,
    standing,
    ...(outcome ? { closure: { outcome, evidence: Array.isArray(closure?.evidence) ? closure.evidence.length : 0, ...(result ? { result } : {}) } } : {}),
    ...(carried !== undefined ? { carried } : {}),
    ...(severCause ? { severCause } : {}),
    ...(declineReason ? { declineReason } : {}),
    ...(createdAtMs !== undefined ? { createdAtMs } : {}),
    ...(updatedAtMs !== undefined ? { updatedAtMs } : {}),
    ...(terminalAtMs !== undefined ? { terminalAtMs } : {}),
  };
}

/** The caller's orders as far as they were read. `unreadable` counts the
 * entries of the answers that are no order, `repeated` the entries that
 * name an order the list already holds: neither is shown, and both are
 * said. An order is listed once, so one row acts on it. */
export interface WorkOrdersPage {
  orders: WorkOrderRead[];
  unreadable: number;
  repeated: number;
  /** Where the next page starts, where there is one. */
  nextCursor?: string;
}

/** The answer of `orders/list` and `orders/pending`; null where it lists
 * nothing a list could be. `before` is what was read so far, where this
 * answer is the next page: its orders come first, and the cursor is the
 * new answer's. */
export function parseWorkOrdersPage(value: unknown, before?: WorkOrdersPage): WorkOrdersPage | null {
  const raw = rawOf(value);
  if (!raw || !Array.isArray(raw.orders)) return null;
  const orders: WorkOrderRead[] = before ? [...before.orders] : [];
  const listed = new Set(orders.map((order) => order.id));
  let unreadable = before?.unreadable ?? 0;
  let repeated = before?.repeated ?? 0;
  for (const entry of raw.orders) {
    const order = parseWorkOrderRead(entry);
    if (!order) unreadable += 1;
    else if (listed.has(order.id)) repeated += 1;
    else {
      listed.add(order.id);
      orders.push(order);
    }
  }
  const nextCursor = textOf(raw.next_cursor);
  return { orders, unreadable, repeated, ...(nextCursor ? { nextCursor } : {}) };
}

/** What a list says of the entries it does not show; nothing where it
 * shows every entry. */
export function workOrdersNotShownWords(page: Pick<WorkOrdersPage, "unreadable" | "repeated">): { unreadable?: string; repeated?: string } {
  return {
    ...(page.unreadable > 0
      ? { unreadable: page.unreadable === 1 ? "1 work order of the answer could not be read and is not shown." : `${page.unreadable} work orders of the answer could not be read and are not shown.` }
      : {}),
    ...(page.repeated > 0
      ? { repeated: page.repeated === 1 ? "1 entry of the answer names a work order that is already listed; it is shown once." : `${page.repeated} entries of the answer name work orders that are already listed; each is shown once.` }
      : {}),
  };
}

// ---------------------------------------------------------------------------
// Words: how an order stands
// ---------------------------------------------------------------------------

/** The one mark of an order's row. */
export type WorkOrderMark =
  | "offered"
  | "run_out"
  | "accepted"
  | "stale_accepted"
  | "closed"
  | "declined"
  | "withdrawn"
  | "replaced"
  | "expired"
  | "ended"
  | "not_known";

const MARK_WORDS: Readonly<Record<WorkOrderMark, { label: string; tone: NoticeTone }>> = {
  offered: { label: "Offered", tone: "warn" },
  run_out: { label: "Run out", tone: "neutral" },
  accepted: { label: "Accepted", tone: "ok" },
  stale_accepted: { label: "Accepted, out of date", tone: "warn" },
  closed: { label: "Closed", tone: "neutral" },
  declined: { label: "Declined", tone: "neutral" },
  withdrawn: { label: "Withdrawn", tone: "neutral" },
  replaced: { label: "Replaced", tone: "neutral" },
  expired: { label: "Expired", tone: "neutral" },
  ended: { label: "Ended", tone: "neutral" },
  not_known: { label: "Not known", tone: "neutral" },
};

const CURRENT = "current";
const OFFER_RAN_OUT = "offer_expired_unobserved";

/** The ways a read finds an accepted order that no input has caught up
 * with: what holds the item is no longer what the order says. */
const STALE_ACCEPTED_WORDS: Readonly<Record<string, string>> = {
  holder_lapsed_unobserved: "The acceptor no longer holds the item. No input has recorded that on the order yet.",
  item_ended_unobserved: "The item ended outside this order. No input has recorded that on the order yet.",
};

/** The states that end an order without a closure, in words. */
const ENDED_WORDS: Readonly<Record<string, { mark: WorkOrderMark; line: string }>> = {
  declined: { mark: "declined", line: "The acceptor declined it." },
  withdrawn: { mark: "withdrawn", line: "The offerer withdrew it." },
  superseded: { mark: "replaced", line: "A later offer replaced it." },
  expired: { mark: "expired", line: "The offer's time ran out before it was answered." },
  lapsed: { mark: "ended", line: "It ended without a closure: its holder no longer held the item." },
  severed: { mark: "ended", line: "It was ended without a closure." },
};

/** Why the host ended a severed order, in words, by the cause its severing
 * decision names. A cause without words here keeps the state's own line:
 * no code is shown in a sentence's place. */
const SEVER_CAUSE_WORDS: Readonly<Record<string, string>> = {
  exchange_withdrawn: "It was ended without a closure: the exchange between the two teams was withdrawn.",
};

/** The cause of an end for a holder's seat that ended. */
const SEAT_ENDED_CAUSE = "party_seat_ended";

/** The end of a holder's seat, said by who saw it, which the kind of the
 * acceptor's party tells: this host saw it where the holder is this team's
 * own; where the order is held on the other side of an exchange this side
 * cannot see that seat, and has the other team's report of it. A party this
 * console cannot read gets neither sentence. */
const SEAT_ENDED_WORDS: Readonly<Record<string, string>> = {
  local: "It was ended without a closure: its holder's seat had ended.",
  counterpart: "It was ended without a closure: the other team reported that its holder's seat had ended.",
};

/** The cause of a severed order's end in words; none where this console
 * has no words for it. */
function severCauseWords(order: WorkOrderRead, cause: string): string | undefined {
  if (cause === SEAT_ENDED_CAUSE) return wordsOf(SEAT_ENDED_WORDS, order.acceptor.kind);
  return wordsOf(SEVER_CAUSE_WORDS, cause);
}

/** Why a declined order was declined, in words, by the reason code its
 * declining decision states. A reason is what whoever declined stated,
 * and the host checked none of it: it is said as the reason given, never
 * as what happened. */
const DECLINE_REASON_WORDS: Readonly<Record<string, string>> = {
  offer_expired: "It was declined; the reason given: the offer's time ran out.",
};

/** The line of an order that ended without a closure: the cause's or the
 * reason's where the read names one this console has words for, and the
 * state's own otherwise. */
function endedLine(order: WorkOrderRead): string {
  const named = order.state === "severed" && order.severCause
    ? severCauseWords(order, order.severCause)
    : order.state === "declined" && order.declineReason
      ? wordsOf(DECLINE_REASON_WORDS, order.declineReason)
      : undefined;
  return named ?? wordsOf(ENDED_WORDS, order.state)?.line ?? "";
}

const CLOSE_OUTCOME_WORDS: Readonly<Record<string, string>> = {
  completed: "Closed as completed.",
  failed: "Closed as failed.",
  cancelled: "Closed as cancelled.",
  handed_over: "Closed: the work was handed over.",
};

/** The mark of an order: its stored state and how it stood when it was
 * read, together. A state or a standing this console does not know is not
 * known, whatever the other says. */
export function workOrderMark(order: Pick<WorkOrderRead, "state" | "standing">): WorkOrderMark {
  if (order.state === "offered") {
    if (order.standing === CURRENT) return "offered";
    return order.standing === OFFER_RAN_OUT ? "run_out" : "not_known";
  }
  if (order.state === "accepted") {
    if (order.standing === CURRENT) return "accepted";
    return wordsOf(STALE_ACCEPTED_WORDS, order.standing) ? "stale_accepted" : "not_known";
  }
  if (order.standing !== CURRENT) return "not_known";
  if (order.state === "closed") return "closed";
  return wordsOf(ENDED_WORDS, order.state)?.mark ?? "not_known";
}

export interface WorkOrderShown {
  mark: WorkOrderMark;
  label: string;
  tone: NoticeTone;
  /** What the order is, how it stands, and its terms: only what the read
   * carries. */
  lines: string[];
}

/** Who looks at an order: a side of it, or an operator of the host that
 * read it by its id and is no party of it. */
export type WorkOrderViewer = WorkOrderSide | "operator";

const KIND_WORDS: Readonly<Record<WorkOrderViewer, Readonly<Record<string, string>>>> = {
  operator: {
    transfer: "An item is offered, whole: an acceptance hands it over.",
    assign: "New work is asked for: an acceptance creates the item for the acceptor.",
  },
  acceptor: {
    transfer: "You are offered this item, whole: accepting makes you its holder.",
    assign: "You are asked to take on this work: accepting creates the item, with you as its holder.",
  },
  offerer: {
    transfer: "You offered this item, whole: an acceptance hands it over.",
    assign: "You asked for this work: an acceptance creates the item for the acceptor.",
  },
};

/** A span of seconds in words, in the largest unit that is whole. */
function spanWords(seconds: number): string {
  const units: Array<[number, string]> = [[86_400, "day"], [3_600, "hour"], [60, "minute"]];
  for (const [size, name] of units) {
    if (seconds >= size && seconds % size === 0) return `${seconds / size} ${name}${seconds / size === 1 ? "" : "s"}`;
  }
  return `${seconds} second${seconds === 1 ? "" : "s"}`;
}

/** The terms of an offer in words: only the terms the read carries. The
 * stated time is said as the instant the offer names, never as a span the
 * console worked out. */
export function workOrderTermsLines(order: Pick<WorkOrderRead, "terms">, formatTime: (ms: number) => string): string[] {
  const { offerExpiresAtMs, holderLeaseSeconds, note } = order.terms;
  const lines: string[] = [];
  if (offerExpiresAtMs !== undefined) lines.push(`The offer stands until ${formatTime(offerExpiresAtMs)}.`);
  if (holderLeaseSeconds !== undefined) lines.push(`Accepted, the acceptor's claim on the item lasts ${spanWords(holderLeaseSeconds)} at a time.`);
  if (note) lines.push(`Note from the offerer: ${note}`);
  return lines;
}

/**
 * What an order's row shows: one mark and the lines under it. `side` is
 * the side the caller asked about; `formatTime` writes an instant.
 */
export function workOrderShown(order: WorkOrderRead, side: WorkOrderViewer, formatTime: (ms: number) => string): WorkOrderShown {
  const mark = workOrderMark(order);
  const lines: string[] = [];
  const kind = wordsOf(KIND_WORDS[side], order.kind);
  if (kind) lines.push(kind);
  switch (mark) {
    case "offered":
      lines.push(side === "acceptor" ? "It waits for your answer." : "It waits for the acceptor's answer.");
      break;
    case "run_out":
      lines.push(order.terms.offerExpiresAtMs !== undefined
        ? `The offer's time ran out at ${formatTime(order.terms.offerExpiresAtMs)}. It can no longer be accepted; no input has recorded that on the order yet.`
        : "The offer's time ran out. It can no longer be accepted; no input has recorded that on the order yet.");
      break;
    case "accepted":
      lines.push(side === "acceptor" ? "You accepted it: you hold the item under this order." : "The acceptor accepted it and holds the item under this order.");
      break;
    case "stale_accepted":
      lines.push("It was accepted.", wordsOf(STALE_ACCEPTED_WORDS, order.standing) ?? "");
      break;
    case "closed":
      lines.push(order.closure ? wordsOf(CLOSE_OUTCOME_WORDS, order.closure.outcome) ?? "Closed." : "Closed.");
      if (order.closure?.outcome === "completed" && order.closure.result) lines.push(`Result from the holder: ${order.closure.result}`);
      if (order.closure && order.closure.evidence > 0) {
        lines.push(order.closure.evidence === 1 ? "The closure names 1 piece of evidence." : `The closure names ${order.closure.evidence} pieces of evidence.`);
      }
      break;
    case "not_known":
      lines.push("How this order stands is not known to this console. Nothing is offered for it.");
      break;
    default:
      lines.push(endedLine(order));
  }
  if (order.state === "offered" && side !== "acceptor" && order.acceptor.kind === "counterpart" && order.carried !== undefined) {
    lines.push(typeof order.carried === "string" ? DELIVERY_LINES[order.carried] : "The host returned a delivery status this console does not recognize.");
  }
  // The terms matter while the offer can still be answered, and are said
  // with a run-out offer's own line otherwise.
  if (mark === "offered") lines.push(...workOrderTermsLines(order, formatTime));
  else if (order.terms.note) lines.push(`Note from the offerer: ${order.terms.note}`);
  return { mark, ...MARK_WORDS[mark], lines: lines.filter(Boolean) };
}

/** What a party is called where the console has no title for it. */
export const PARTY_WITHOUT_A_TITLE = "Another party";

/** A party in words: its title where `titleOf` has one for the owner's id,
 * and a neutral word otherwise. The id never leads: it stays a detail of
 * the row. */
export function workOrderPartyWords(party: WorkOrderParty, titleOf: (ownerId: string) => string | undefined): string {
  if (party.kind === "local") return titleOf(party.ownerId) || PARTY_WITHOUT_A_TITLE;
  if (party.kind === "counterpart") return "Another team, through a declared exchange";
  return "Not known";
}

/** What an order is about, in a title: the proposed item's own title, the
 * item's title where `titleOf` has one, and "A work item" otherwise (its
 * id stays a detail). */
export function workOrderSubjectTitle(subject: WorkOrderSubject, titleOf: (itemId: string) => string | undefined): string {
  if (subject.kind === "proposed") return subject.title;
  if (subject.kind === "item") return titleOf(subject.itemId) ?? "A work item";
  return "Work this console cannot read";
}

// ---------------------------------------------------------------------------
// The door, and what a row offers
// ---------------------------------------------------------------------------

/** What can be done with an order. `sever` is the offerer's end of an
 * accepted order whose holder is gone or holds the item no longer. */
export type WorkOrderAction = "accept" | "decline" | "withdraw" | "close" | "sever";

/** Everything the console can send: an offer, and the actions. */
export type WorkOrderWrite = "offer" | WorkOrderAction;

/** What this console's order door takes. The gateway's doors serve an
 * offer and the five actions to a console that may write; a console that
 * is read-only (a candidate launch is one) offers none of them. */
export interface WorkOrderDoor {
  readOnly: boolean;
  /** Whether the methods the gateway lists for this caller hold the order
   * writes. Absent: nothing is said of it, and the door is as its
   * `readOnly` says. Anything else but `true` (the host of the panel says
   * `false` where a write method is not listed) closes every write, with a
   * sentence of its own: the caller may see work orders and not change
   * them. */
  writes?: boolean;
  /** Whether the host of the panel says that the caller is an operator of
   * the host: the Console's own access view (the runtime's admin
   * permission; every caller where access is not enforced). No read
   * carries it and nothing here works it out; only `true` counts. An
   * operator may read one order by its id and end it though no party. */
  operator?: boolean;
}

/** Whether the door takes a write. Only a door that says in so many words
 * that it is not read-only does: a door that says anything else, or
 * nothing, is read as read-only. */
function doorWrites(door: WorkOrderDoor | null | undefined): boolean {
  return doorClosedWords(door) === null;
}

/** What the console says where a read-only console shows work orders. */
export const WORK_ORDERS_READ_ONLY = "This console is read-only. Work orders are shown as they are, and nothing can be changed here.";

/** What the console says where the caller may see work orders and the
 * host's access settings give it no order write. */
export const WORK_ORDERS_NO_WRITE_ACCESS = "You can see work orders here, but the host's access settings do not let you change them.";

/** Why the door takes no write, in a sentence; null where it takes them.
 * A read-only console says so first: that holds for everyone, whatever
 * the caller's access. */
function doorClosedWords(door: WorkOrderDoor | null | undefined): string | null {
  if (door?.readOnly !== false) return WORK_ORDERS_READ_ONLY;
  return door.writes === undefined || door.writes === true ? null : WORK_ORDERS_NO_WRITE_ACCESS;
}

/** Whether the read carries a seat for the order's holder: the host can
 * know a holder to be gone only where its seat was pinned. */
function holderSeated(order: WorkOrderRead): boolean {
  return order.acceptor.kind === "local" && order.acceptor.seated === true;
}

/** The actions an order's own state admits for a side, whatever the door
 * takes: an offer that still stands is answered by its acceptor and
 * withdrawn by its offerer; an accepted order is closed by its acceptor.
 * An order whose standing is anything but current admits none of those:
 * the console does not send them to an order it knows to be out of date.
 *
 * The offerer's end of an accepted order (a sever) is for a holder that
 * is gone. Where the read says the holder holds the item no longer, the
 * read says so. Where the order reads as current, a read cannot tell
 * whether the holder's seat has ended (the host answers that only to the
 * input): the end is then offered as a question to the host, and only
 * where the read carries the holder's seat, without which the host ends
 * nothing. */
function admitted(order: WorkOrderRead, side: WorkOrderSide): WorkOrderAction[] {
  // A side that is neither is no side: nothing is offered for it.
  if (side !== "acceptor" && side !== "offerer") return [];
  const mark = workOrderMark(order);
  if (mark === "offered" && side === "acceptor") return acceptWithheld(order) ? ["decline"] : ["accept", "decline"];
  if (mark === "offered") return decidedByTheOtherSide(order) ? [] : ["withdraw"];
  if (mark === "accepted" && side === "acceptor") return ["close"];
  // The end of an accepted order is for a holder of this team's own work: an
  // order held on the other side of an exchange is not ended here.
  if (side === "offerer" && mark === "stale_accepted" && order.acceptor.kind === "local") return ["sever"];
  if (side === "offerer" && mark === "accepted" && holderSeated(order)) return ["sever"];
  return [];
}

/** Whether an acceptance is withheld: accepting takes custody, so it is
 * offered only for an order whose kind this console has words for, whose
 * subject it can read, and whose two parties it can read. */
function acceptWithheld(order: WorkOrderRead): boolean {
  return !wordsOf(KIND_WORDS.acceptor, order.kind) || order.subject.kind === "not_known" || order.offerer.kind === "not_known" || order.acceptor.kind === "not_known";
}

/** Whether an offer is decided on the other side of an exchange: its
 * offerer cannot withdraw it on its own side. Told by the kind of the
 * acceptor's party, never by a name. */
function decidedByTheOtherSide(order: WorkOrderRead): boolean {
  return order.acceptor.kind === "counterpart";
}

/** What a row says of an action it withholds though the order still waits
 * for it; none where it withholds nothing, and none on a read-only
 * console, which says of itself that it offers nothing. */
export function workOrderWithheldWords(order: WorkOrderRead, side: WorkOrderSide, door: WorkOrderDoor | null | undefined): string[] {
  if (!doorWrites(door)) return [];
  const mark = workOrderMark(order);
  if (mark === "stale_accepted" && side === "offerer" && decidedByTheOtherSide(order)) {
    return ["This work order is held on the other side of an exchange: it cannot be ended here."];
  }
  if (mark !== "offered") return [];
  if (side === "acceptor" && acceptWithheld(order)) {
    return ["This console cannot read what this work order asks or who its parties are, so it cannot be accepted here. It can be declined."];
  }
  if (side === "offerer" && decidedByTheOtherSide(order)) return ["The other team decides this offer on its own side: it cannot be withdrawn here."];
  return [];
}

const ACTION_LABELS: Readonly<Record<Exclude<WorkOrderAction, "sever">, string>> = {
  accept: "Accept",
  decline: "Decline",
  withdraw: "Withdraw",
  close: "Close with evidence",
};

/** One action of an order's row. `hint` is what the row says under the
 * action where sending it is a question to the host (`asksTheHost`).
 * `confirm` is the second step of an action that cannot be taken back:
 * what the row says before anything is sent, and the label of the button
 * that sends it. */
export interface WorkOrderActionOffered {
  action: WorkOrderAction;
  label: string;
  hint?: string;
  asksTheHost?: true;
  confirm?: { words: string; label: string };
}

/** What the row says under the end of an order that reads as current. */
export const SEVER_ASKS_THE_HOST = "Ask the host to check the holder. It decides from the seat and item as they stand now.";

/** The second step of the end of an order the read says is out of date. */
export const SEVER_CONFIRM = { words: "Ending a work order cannot be taken back.", label: "End the work order" } as const;

/** The second step of the end of an order that reads as current: a
 * question to the host, not a promise. */
export const SEVER_ASK_CONFIRM = {
  words: "The host will check whether this order can be ended. Ending it cannot be taken back.",
  label: "Ask the host to end it",
} as const;

/** How the offerer's end of an accepted order is offered: plainly where
 * the read says the holder holds the item no longer, and as a question
 * to the host where the order reads as current. Either way nothing is
 * sent before its second step. */
function severOffered(order: WorkOrderRead): WorkOrderActionOffered {
  return workOrderMark(order) === "stale_accepted"
    ? { action: "sever", label: "End this work order", confirm: SEVER_CONFIRM }
    : { action: "sever", label: "End it if the holder is gone", hint: SEVER_ASKS_THE_HOST, asksTheHost: true, confirm: SEVER_ASK_CONFIRM };
}

/**
 * The actions an order's row offers: those its state admits for the side
 * asked about, on a console that may write. Everything else is absent: a
 * row shows no control that would be refused.
 */
export function workOrderActions(order: WorkOrderRead, side: WorkOrderSide, door: WorkOrderDoor | null | undefined): WorkOrderActionOffered[] {
  if (!doorWrites(door)) return [];
  return admitted(order, side).map((action) => (action === "sever" ? severOffered(order) : { action, label: ACTION_LABELS[action] }));
}

/**
 * Why an order's row offers nothing though its state admits an action:
 * the console is read-only, or the caller may not change work orders.
 * Null where the row offers every action its state admits, and where its
 * state admits none (the row's own lines say how it stands).
 */
export function workOrderNoActionWords(order: WorkOrderRead, side: WorkOrderSide, door: WorkOrderDoor | null | undefined): string | null {
  return admitted(order, side).length > 0 ? doorClosedWords(door) : null;
}

// ---------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------

/** A request the console may send, or why it builds none. */
export type WorkOrderRequest = { ok: true; params: Raw } | { ok: false; why: string };

/** The key of an act: the text itself, or where to get it. It is asked for
 * only once a request can be built, so no key is made for a request that
 * is not sent, and it is asked WITH what the request carries beside the
 * key: the same act with other content is another request and needs
 * another key. */
export type WorkOrderKey = string | ((content: Readonly<Record<string, unknown>>) => string);

function keyOf(key: WorkOrderKey, content: Raw): string {
  return (typeof key === "function" ? key(content) : key).trim();
}

const NO_KEY = "The request has no key, so nothing was sent.";

const NOT_OFFERED = "This is not offered for the work order as it was read, so nothing was sent. Read the work orders again.";

/** How an order is closed: the outcomes a person can state here. A work
 * order handed over is closed by the order that takes it over, not here. */
export const CLOSE_OUTCOMES: readonly { value: string; label: string }[] = [
  { value: "completed", label: "Completed" },
  { value: "failed", label: "Failed" },
  { value: "cancelled", label: "Cancelled" },
];

/** What a close form holds. */
export interface CloseDraft {
  outcome: string;
  /** The ids of evidence recorded on the item, as typed: one per line or
   * separated by commas. */
  evidence: string;
  /** Optional text from the holder to the offerer on completion. */
  result?: string;
}

/** The evidence ids a form names, each once, in the order typed. */
export function evidenceIdsOf(text: string): string[] {
  return [...new Set(text.split(/[\n,]/).map((id) => id.trim()).filter(Boolean))];
}

/** What a close form says before it is sent, where it cannot be: the
 * outcome is none of the three, or a completed close names no evidence
 * (the gateway refuses one). Null where the form can be sent. */
export function closeDraftProblem(draft: CloseDraft): string | null {
  if (!CLOSE_OUTCOMES.some((outcome) => outcome.value === draft.outcome)) return "Choose how the work ended.";
  if (draft.outcome === "completed" && evidenceIdsOf(draft.evidence).length === 0) {
    return "Closing as completed needs evidence: name at least one piece of evidence recorded on the item.";
  }
  return null;
}

/**
 * The request of an action on an order. Built only where the order's row
 * offers that action ({@link workOrderActions}); it names the order's
 * version AS IT WAS READ, and `key` is the key of the act (the same act
 * sent again carries the same key, and changes nothing twice). `input` is
 * the decline's note or the close's form.
 */
export function workOrderActionRequest(
  action: WorkOrderAction,
  order: WorkOrderRead,
  side: WorkOrderSide,
  door: WorkOrderDoor | null | undefined,
  key: WorkOrderKey,
  input: { note?: string; close?: CloseDraft } = {},
): WorkOrderRequest {
  if (!workOrderActions(order, side, door).some((offered) => offered.action === action)) return { ok: false, why: NOT_OFFERED };
  let more: Raw = {};
  if (action === "decline") {
    const note = input.note?.trim();
    more = { reason: { code: "unspecified", ...(note ? { note } : {}) } };
  }
  if (action === "close") {
    const draft = input.close;
    const problem = draft ? closeDraftProblem(draft) : "Choose how the work ended.";
    if (!draft || problem) return { ok: false, why: problem ?? NOT_OFFERED };
    const result = draft.outcome === "completed" && draft.result?.trim() ? draft.result : undefined;
    more = { outcome: draft.outcome, evidence: evidenceIdsOf(draft.evidence).map((evidence_id) => ({ kind: "item", evidence_id })), ...(result ? { result } : {}) };
  }
  const content: Raw = { order_id: order.id, expected_version: order.version, ...more };
  const operationKey = keyOf(key, content);
  if (!operationKey) return { ok: false, why: NO_KEY };
  return { ok: true, params: { ...content, operation_key: operationKey } };
}

// ---------------------------------------------------------------------------
// An operator's end of an order by its id
// ---------------------------------------------------------------------------

/** Whether the door says the caller is an operator, on a console that may
 * write. */
export function workOrderOperatorDoor(door: WorkOrderDoor | null | undefined): boolean {
  return doorWrites(door) && door?.operator === true;
}

/**
 * What an operator may do with an order it read by its id: end an accepted
 * order whose holder is gone, exactly as its offerer may (plainly where
 * the read says the holder holds the item no longer; as a question to the
 * host where it reads as current and the read carries the holder's seat).
 * Nothing else: an operator answers no offer, withdraws none and closes
 * none. Nothing at all where the door does not say the caller is one.
 */
export function workOrderOperatorActions(order: WorkOrderRead, door: WorkOrderDoor | null | undefined): WorkOrderActionOffered[] {
  if (!workOrderOperatorDoor(door)) return [];
  return admitted(order, "offerer").filter((action) => action === "sever").map(() => severOffered(order));
}

/** What the operator's form says of an order that offers no end. */
export const OPERATOR_NOTHING_TO_END = "Nothing can be ended for this work order as it reads: only an accepted work order whose holder is gone is ended here.";

/** The request of an operator's end of an order: built only where
 * {@link workOrderOperatorActions} offers it, naming the version that was
 * read by the id. */
export function workOrderOperatorSeverRequest(order: WorkOrderRead, door: WorkOrderDoor | null | undefined, key: WorkOrderKey): WorkOrderRequest {
  if (!workOrderOperatorActions(order, door).some((offered) => offered.action === "sever")) return { ok: false, why: NOT_OFFERED };
  const content: Raw = { order_id: order.id, expected_version: order.version };
  const operationKey = keyOf(key, content);
  if (!operationKey) return { ok: false, why: NO_KEY };
  return { ok: true, params: { ...content, operation_key: operationKey } };
}

/** The id an operator typed, as the door reads it: without the space
 * around it; null where nothing was typed. */
export function workOrderIdOf(typed: string): string | null {
  const id = typed.trim();
  return id.length > 0 ? id : null;
}

// ---------------------------------------------------------------------------
// The offer form
// ---------------------------------------------------------------------------

/** What an offer form holds. */
export interface OfferDraft {
  /** `assign`: ask a member to take on new work. `transfer`: hand an item
   * the caller holds over, whole. */
  kind: "assign" | "transfer";
  /** The member the work is offered to, by its name in the team. */
  acceptor: string;
  /** Assign: the proposed item. */
  title: string;
  description: string;
  /** Transfer: the item, and its revision as the form showed it. */
  itemId: string;
  itemRevision: number | null;
  /** When the offer runs out, as an instant in milliseconds; null for an
   * offer that states no time. */
  offerExpiresAtMs: number | null;
  /** The lease the acceptor's claim gets, in whole seconds, as typed;
   * empty for none. */
  holderLeaseSeconds: string;
  note: string;
}

export function emptyOfferDraft(): OfferDraft {
  return { kind: "assign", acceptor: "", title: "", description: "", itemId: "", itemRevision: null, offerExpiresAtMs: null, holderLeaseSeconds: "", note: "" };
}

/** The fields of an offer form that can be at fault. */
export type OfferField = "acceptor" | "title" | "item" | "offer_expires_at" | "holder_lease_seconds";

/** The longest lease the host takes for a holder's claim: 365 days. */
export const MAX_HOLDER_LEASE_SECONDS = 365 * 24 * 60 * 60;

const LEASE_OUT_OF_BOUNDS = `The lease is a whole number of seconds, from 1 to ${MAX_HOLDER_LEASE_SECONDS} (365 days).`;

/** An offer the console may send, or what is at fault in the form. */
export type OfferRequest = { ok: true; params: Raw } | { ok: false; errors: Partial<Record<OfferField, string>>; why?: string };

/** What the offer form says where this console cannot offer work: it is
 * read-only, or the caller may not change work orders. Null where it can. */
export function offerClosedWords(door: WorkOrderDoor | null | undefined): string | null {
  return doorClosedWords(door);
}

/**
 * The request of an offer: the kind, the acceptor as a member of this team
 * by name, the subject, and the terms the form states (none where it
 * states none). `nowMs` is the moment of sending: an offer whose stated
 * time has already passed is not sent. The item of a transfer is named
 * with the revision the form SHOWED.
 */
export function offerRequest(draft: OfferDraft, door: WorkOrderDoor | null | undefined, key: WorkOrderKey, nowMs: number): OfferRequest {
  const closed = offerClosedWords(door);
  if (closed) return { ok: false, errors: {}, why: closed };
  const errors: Partial<Record<OfferField, string>> = {};
  const acceptor = draft.acceptor.trim();
  if (!acceptor) errors.acceptor = "Choose who the work is offered to.";
  let subject: Raw | null = null;
  if (draft.kind === "assign") {
    const title = draft.title.trim();
    const description = draft.description.trim();
    if (!title) errors.title = "Say what the work is, in a title.";
    else subject = { proposed: { title, ...(description ? { description } : {}) } };
  } else {
    const itemId = draft.itemId.trim();
    if (!itemId) errors.item = "Choose the item to hand over.";
    else if (draft.itemRevision === null) errors.item = "The console did not show this item's version, so it cannot be offered. Read the item again.";
    else subject = { item: { item_id: itemId, item_revision: draft.itemRevision } };
  }
  const terms: Raw = {};
  if (draft.offerExpiresAtMs !== null) {
    if (!Number.isFinite(draft.offerExpiresAtMs) || draft.offerExpiresAtMs <= nowMs) errors.offer_expires_at = "The time the offer stands until must be later than now.";
    else terms.offer_expires_at = new Date(draft.offerExpiresAtMs).toISOString();
  }
  const lease = draft.holderLeaseSeconds.trim();
  if (lease) {
    if (!/^[1-9][0-9]*$/.test(lease) || !(Number(lease) <= MAX_HOLDER_LEASE_SECONDS)) errors.holder_lease_seconds = LEASE_OUT_OF_BOUNDS;
    else terms.holder_lease_seconds = Number(lease);
  }
  const note = draft.note.trim();
  if (note) terms.note = note;
  if (Object.keys(errors).length > 0 || !subject) return { ok: false, errors };
  const content: Raw = {
    kind: draft.kind,
    acceptor: { kind: "member", member: acceptor },
    subject,
    ...(Object.keys(terms).length ? { terms } : {}),
  };
  const operationKey = keyOf(key, content);
  if (!operationKey) return { ok: false, errors: {}, why: NO_KEY };
  return { ok: true, params: { operation_key: operationKey, ...content } };
}

/** What the offer form says of the time it states, before the offer is
 * sent: the instant itself. Null where the form states none. */
export function offerStatedTimeWords(draft: Pick<OfferDraft, "offerExpiresAtMs">, formatTime: (ms: number) => string): string | null {
  return draft.offerExpiresAtMs === null || !Number.isFinite(draft.offerExpiresAtMs)
    ? null
    : `The offer stands until ${formatTime(draft.offerExpiresAtMs)}. After that it can no longer be accepted.`;
}

// ---------------------------------------------------------------------------
// Answers
// ---------------------------------------------------------------------------

/** What a write came to, where the gateway took it. */
export type WorkOrderOutcome =
  /** The input committed. */
  | { kind: "committed"; orderId: string; state?: string }
  /** The same request was sent before under the same key: nothing was
   * written, and this is the first answer. */
  | { kind: "replayed"; orderId: string; state?: string }
  /** The key was used before for another request. Nothing was written. */
  | { kind: "conflict" };

/** The answer of a write; null where it is no outcome the console knows. */
export function parseWorkOrderOutcome(value: unknown): WorkOrderOutcome | null {
  const raw = rawOf(value);
  if (raw?.outcome === "conflict") return { kind: "conflict" };
  if (raw?.outcome !== "committed" && raw?.outcome !== "replayed") return null;
  const receipt = rawOf(raw.receipt);
  const orderId = textOf(receipt?.order_id);
  if (!orderId) return null;
  const state = textOf(receipt?.state);
  return { kind: raw.outcome, orderId, ...(state ? { state } : {}) };
}

/** What the console says of a write the door committed, by the state the
 * receipt gives the order. A write has the one state it leads to; the end
 * of an accepted order has two, and the receipt says which. */
const DONE_WORDS: Readonly<Record<WorkOrderWrite, Readonly<Record<string, string>>>> = {
  offer: { offered: "The work was offered. It waits for the acceptor's answer." },
  accept: { accepted: "Accepted. You hold the item under this work order." },
  decline: { declined: "Declined." },
  withdraw: { withdrawn: "Withdrawn. The offer no longer stands." },
  close: { closed: "The work order is closed." },
  sever: {
    severed: "The work order is ended. The item is no longer held under it.",
    lapsed: "The work order is ended: its holder held the item no longer.",
  },
};

/** What the console says where a write was sent and its answer cannot be
 * read: it affirms nothing. */
export const WORK_ORDER_ANSWER_UNREADABLE = "The gateway's answer could not be read, so the console cannot say whether this was done. The work orders are being read again.";

/** What the console says where the answer's receipt is not of what was
 * sent (another order, or a state the write does not lead to): it affirms
 * nothing. */
export const WORK_ORDER_RECEIPT_MISMATCH = "The gateway's answer is not the receipt of what was sent, so the console cannot say whether this was done. The work orders are being read again.";

/** What the console says of an answer that the same request got before: a
 * receipt of what that request did then, and no view of the present. */
export const WORK_ORDER_REPLAYED = "This request was already taken before, and nothing was changed again. The work orders are being read again: see how it stands now.";

/** What the console says of a key that was used for another request. The
 * host keeps a key only for a request it took, so the answer also says
 * that the earlier request under this key was taken. */
export const WORK_ORDER_KEY_CONFLICT = "The host already took another request under this request's key, so this one changed nothing. The work orders are being read again: see what stands, then send this again if it is still wanted.";

/**
 * What the console says of an outcome. `orderId` is the order the write
 * named (none for an offer, which names no order). A committed or replayed
 * answer is said as done only where its receipt is of that order and gives
 * a state the write leads to; `settled` says whether the console knows what
 * came of the act (it does not for a receipt that does not match).
 */
export function workOrderOutcomeWords(write: WorkOrderWrite, outcome: WorkOrderOutcome, orderId?: string): { tone: NoticeTone; text: string; settled: boolean; done: boolean } {
  if (outcome.kind === "conflict") return { tone: "warn", text: WORK_ORDER_KEY_CONFLICT, settled: true, done: false };
  const done = outcome.state !== undefined ? wordsOf(DONE_WORDS[write], outcome.state) : undefined;
  if (!done || (orderId !== undefined && outcome.orderId !== orderId)) return { tone: "warn", text: WORK_ORDER_RECEIPT_MISMATCH, settled: false, done: false };
  if (outcome.kind === "replayed") return { tone: "ok", text: WORK_ORDER_REPLAYED, settled: true, done: true };
  return { tone: "ok", text: done, settled: true, done: true };
}

// ---------------------------------------------------------------------------
// Refusals
// ---------------------------------------------------------------------------

/** The JSON-RPC code every refusal of the order doors has; the refusal's
 * own code is `data.kind`. */
export const WORK_ORDER_REFUSED_CODE = -32061;

/** A refusal of the order doors: its code, and the typed members beside
 * it. `origin` says what answered where it is not the order service: the
 * gateway (access, a read-only console, any other error it answered), or
 * the console itself, which sent nothing. */
export interface WorkOrderRefusal {
  kind: string;
  data: Raw;
  /** The gateway's own text, for the technical details only. */
  detail: string;
  origin?: "gateway" | "console";
  /** The JSON-RPC code of an answer that is the gateway's own. */
  code?: number;
}

/**
 * The refusal an error of the console transport carries. The order
 * service's own is told by the code and `data.kind`; any other error the
 * gateway answered is its own (`origin: gateway`). Null where no answer
 * came (a timeout, a lost connection): only then may the write have been
 * made.
 */
export function workOrderRefusalOf(error: unknown): WorkOrderRefusal | null {
  const failure = error as { rpcError?: { code?: unknown; message?: unknown; data?: unknown }; responseRpcError?: { code?: unknown; message?: unknown; data?: unknown }; workOrderNotSent?: unknown; message?: unknown } | null;
  const rpc = failure?.rpcError ?? failure?.responseRpcError;
  // A request the console itself did not send (the host of the panel marks
  // such an error in so many words): nothing reached the door.
  if (!rpc && failure?.workOrderNotSent === true) return { kind: "", data: {}, detail: textOf(failure.message)?.trim() ?? "", origin: "console" };
  if (!rpc) return null;
  const data = rawOf(rpc.data) ?? {};
  const detail = textOf(rpc.message)?.trim() ?? "";
  const kind = textOf(data.kind) ?? "";
  if (rpc.code === WORK_ORDER_REFUSED_CODE && kind) return { kind, data, detail };
  return { kind, data, detail, origin: "gateway", ...(typeof rpc.code === "number" ? { code: rpc.code } : {}) };
}

/** The refusal's code that says one thing for every failure on an
 * acceptor's side, and for an authority that is not current. */
export const GENERIC_REFUSAL = "authority_not_live";

/** The one sentence of {@link GENERIC_REFUSAL}. The host gives this one
 * answer for several causes and does not say which: the sentence says
 * that, and guesses none. */
export const GENERIC_REFUSAL_WORDS = "The host did not take this, and answers with the one answer it gives for several causes: it does not say which. Nothing was changed.";

/** What the console says of a refusal whose code it does not know: it
 * cannot say what the refusal did. */
export const UNKNOWN_REFUSAL_WORDS = "The request was refused with an answer this console has no words for. It cannot say whether anything was changed. The work orders are being read again.";

/** What the console says of an error the gateway answered that is no
 * refusal of the order service, and none of the door's own answers below:
 * it cannot say what the error left behind. */
export const GATEWAY_ERROR_WORDS = "The gateway answered an error. The console cannot say whether anything was changed. The work orders are being read again.";

/** The door's own answers, told by `data.kind`: the caller's access, a
 * read-only console, a host without a work ledger, and an error of the
 * ledger itself. `write` is said of a write, `read` of a read. The ledger's
 * error says nothing of what it left behind, so neither does the console. */
const GATEWAY_WORDS: Readonly<Record<string, { write: string; read: string }>> = {
  access_denied: {
    write: "The host's access settings do not allow you to do this with work orders. Nothing was changed.",
    read: "The host's access settings do not let you see these work orders.",
  },
  read_only: {
    write: "This console is read-only. Nothing was changed.",
    read: "This console is read-only, and the host did not answer this read.",
  },
  workgraph_unavailable: {
    write: "This host has no shared work ledger set up, so it keeps no work orders. Nothing was changed.",
    read: "This host has no shared work ledger set up, so it keeps no work orders.",
  },
  workgraph_error: {
    write: "The host's work ledger answered an error. The console cannot say whether anything was changed. The work orders are being read again.",
    read: "The host's work ledger answered an error, so these work orders could not be read.",
  },
};

/** The gateway's codes for an access refusal and for a request it could
 * not take, where the answer carries no kind. */
const ACCESS_DENIED_CODE = -32030;
const INVALID_PARAMS_CODE = -32602;

/** What the console says where the gateway could not read a request that
 * holds nothing a person typed: the console wrote it. */
export const GATEWAY_REQUEST_NOT_READ_WORDS = "The gateway could not read the request as this console wrote it. Nothing was changed: reload the console, and tell the host's operator if it stays.";

/** What the console says where the gateway did not take a request that
 * holds what a person typed in a form: a value is at fault. Where the
 * answer carries the gateway's own text (the detail), the detail says
 * which value; where it carries none, the sentence promises none. */
export const FORM_VALUE_NOT_TAKEN_WORDS = "The host did not take a value of the form. Nothing was changed: the details say which value, so change it and send it again.";
export const FORM_VALUE_NOT_TAKEN_NO_DETAIL_WORDS = "The host did not take a value of the form. Nothing was changed: check the values, then send it again.";

/** The writes that carry what a person typed. */
const WRITES_WITH_TYPED_VALUES: readonly WorkOrderWrite[] = ["offer", "decline", "close"];

function gatewayKindOf(refusal: WorkOrderRefusal): string {
  if (wordsOf(GATEWAY_WORDS, refusal.kind)) return refusal.kind;
  return refusal.code === ACCESS_DENIED_CODE ? "access_denied" : "";
}

function gatewayWords(refusal: WorkOrderRefusal, write?: WorkOrderWrite): string {
  const own = wordsOf(GATEWAY_WORDS, gatewayKindOf(refusal));
  if (own) return own.write;
  if (refusal.code !== INVALID_PARAMS_CODE) return GATEWAY_ERROR_WORDS;
  if (!write || !WRITES_WITH_TYPED_VALUES.includes(write)) return GATEWAY_REQUEST_NOT_READ_WORDS;
  return refusal.detail ? FORM_VALUE_NOT_TAKEN_WORDS : FORM_VALUE_NOT_TAKEN_NO_DETAIL_WORDS;
}

/** One sentence per code. The input that is refused for `offer_expired` or
 * `order_state_mismatch` may itself have recorded what it found on the
 * order (an offer that had run out, a holder that held no longer): of
 * those two the console does not say that nothing was changed. */
const REFUSAL_WORDS: Readonly<Record<string, string>> = {
  actor_required: "The host does not know who you are for work orders, so nothing was done. Sign in, then try again.",
  not_intended_acceptor: "This work order was not offered to you. Nothing was changed.",
  not_offerer: "You did not offer this work order. Nothing was changed.",
  not_holder: "You do not hold this item under the work order. Nothing was changed.",
  stale_order_version: "The work order changed since it was shown here. Nothing was changed. The work orders are being read again: decide on what is shown then.",
  order_state_mismatch: "The work order is not in the state this needs, so this was not taken. The work orders are being read again: see how it stands now.",
  offer_expired: "The offer's time had run out, so this was not taken. The work orders are being read again: see how it stands now.",
  item_revision_moved: "The item changed since it was offered. Nothing was changed: it has to be offered again as it is now.",
  old_owner_mismatch: "The offerer does not hold this item, so it cannot be handed over. Nothing was changed.",
  old_owner_lease_expired: "The offerer's hold on the item has run out, so it cannot be handed over. Nothing was changed.",
  item_not_transferable: "The item is in a state in which it cannot be handed over. Nothing was changed.",
  acceptor_not_seated: "The member this is offered to has no seat now. Nothing was changed.",
  parent_not_held: "You do not hold the item this work would belong under. Nothing was changed.",
  order_pending: "The item already has a work order waiting for an answer. Nothing was changed: withdraw that one, or wait for its answer.",
  order_held: "The item is held under a work order, and changes only through it. Nothing was changed.",
  order_close_required: "The item is held under a work order and must be closed through it. Nothing was changed.",
  evidence_required: "Closing a work order as completed needs evidence. Nothing was changed: name evidence recorded on the item.",
  evidence_unknown: "A piece of evidence that was named is not current evidence of the item. Nothing was changed: check the ids.",
  attention_target_occupied: "The one who would take this work is attending to other work now. Nothing was changed: try again later.",
  authority_fence_unsupported: "This team's storage cannot take this work order. Nothing was changed.",
  protocol_unsupported: "This host speaks another version of work orders than the offer. Nothing was changed.",
  custody_stays_local: "A whole item cannot be handed to another team. Nothing was changed: ask the other team for new work instead.",
  counterpart_decides: "This work order is decided on the other side of its exchange. Nothing was changed.",
  order_not_found: "The work order was not found, or you are no party of it. Nothing was changed.",
  operation_not_served: "This host does not serve this action on a work order. Nothing was changed.",
  authority_not_installed: "This team is governed and has no authority for work orders set up. Nothing was changed: ask the host's operator.",
  // A required host fact was unavailable. The answer does not say which fact.
  authority_not_known: "The host could not confirm what this request depends on. Nothing was changed. You can try the same request again.",
};

/** The refusal codes this console has a sentence of their own for. */
export const REFUSALS_WITH_A_SENTENCE: readonly string[] = [...Object.keys(REFUSAL_WORDS), GENERIC_REFUSAL];

/** Where the same code says another thing of one write: the caller is the
 * party the plain sentence names, or the write stands on another fact. */
const REFUSAL_WORDS_OF_A_WRITE: Readonly<Partial<Record<WorkOrderWrite, Readonly<Record<string, string>>>>> = {
  offer: {
    item_revision_moved: "The item changed since this form showed it. Nothing was changed: read the item again, then offer it as it is now.",
    old_owner_mismatch: "You do not hold this item, so you cannot hand it over. Nothing was changed.",
    old_owner_lease_expired: "Your hold on this item has run out, so you cannot hand it over. Nothing was changed.",
  },
  accept: {
    attention_target_occupied: "You are attending to other work now. Nothing was changed: try again later.",
  },
  withdraw: {
    not_offerer: "You did not offer this work order, so you cannot withdraw it. Nothing was changed.",
  },
  sever: {
    not_offerer: "You did not offer this work order, so you cannot end it. Nothing was changed.",
    item_revision_moved: "The item changed while this was decided. Nothing was changed. The work orders are being read again: decide on what is shown then.",
  },
};

/**
 * A refusal in one sentence a person can act on. Told by the refusal's
 * code, and by the write that was sent where the same code says another
 * thing of it: its text is the technical detail and is never read. The one
 * generic code has the one sentence that guesses nothing; a code this
 * console does not know has the sentence that says it cannot tell; an
 * error that is not the order service's is said as the gateway's, in the
 * door's own sentence where it is one of the door's own answers.
 */
export function workOrderRefusalWords(refusal: WorkOrderRefusal, write?: WorkOrderWrite): string {
  if (refusal.origin === "console") return "The console sent nothing: it cannot reach the work order door. Nothing was changed.";
  if (refusal.origin === "gateway") return gatewayWords(refusal, write);
  if (refusal.kind === GENERIC_REFUSAL) return GENERIC_REFUSAL_WORDS;
  const ofWrite = write ? REFUSAL_WORDS_OF_A_WRITE[write] : undefined;
  return (ofWrite ? wordsOf(ofWrite, refusal.kind) : undefined) ?? wordsOf(REFUSAL_WORDS, refusal.kind) ?? UNKNOWN_REFUSAL_WORDS;
}

/** What the console says where the host has no order to show for an id:
 * the host gives one answer for an id no order has and for an order the
 * caller may not read, and the console says both. */
export const WORK_ORDER_NOT_FOUND_BY_ID = "The host shows no work order for this id: none has it, or it is not one you may read.";

/** What the console says where it did not send a read at all. */
export const WORK_ORDERS_READ_NOT_SENT = "The console did not send this read: it cannot reach the work order door.";

/** What the console says where a list could not be read and the answer is
 * none it has words for. */
export const WORK_ORDERS_READ_REFUSED = "The host did not answer this read of work orders.";

/**
 * A refused READ in one sentence. A read changes nothing, so no sentence
 * here speaks of a change. The door's own answers have their read
 * sentence; a caller the host does not know is told to sign in; anything
 * else is the plain sentence, with the gateway's text as a detail.
 */
/** Whether a refused read says that there is no work ledger to keep work
 * orders in (the gateway's own answer, told by its kind): nothing can then
 * be offered or changed there, and the panel offers no write. */
export function workOrdersUnavailableBy(refusal: WorkOrderRefusal): boolean {
  return refusal.origin === "gateway" && gatewayKindOf(refusal) === "workgraph_unavailable";
}

export function workOrderReadRefusalWords(refusal: WorkOrderRefusal): string {
  if (refusal.origin === "console") return WORK_ORDERS_READ_NOT_SENT;
  if (refusal.origin === "gateway") return wordsOf(GATEWAY_WORDS, gatewayKindOf(refusal))?.read ?? WORK_ORDERS_READ_REFUSED;
  if (!refusal.origin && refusal.kind === "order_not_found") return WORK_ORDER_NOT_FOUND_BY_ID;
  if (!refusal.origin && refusal.kind === "actor_required") return "The host does not know who you are for work orders. Sign in, then read them again.";
  return WORK_ORDERS_READ_REFUSED;
}

/** Whether to release the key of this act. Keep it when the outcome is
 * unknown or a known refusal invites a retry of the same request. */
export function workOrderRefusalSettles(refusal: WorkOrderRefusal): boolean {
  if (refusal.origin === "console") return true;
  if (refusal.origin === "gateway") {
    const kind = gatewayKindOf(refusal);
    return kind ? kind !== "workgraph_error" : refusal.code === INVALID_PARAMS_CODE;
  }
  return refusal.kind !== "authority_not_known" && REFUSALS_WITH_A_SENTENCE.includes(refusal.kind);
}
