// Work orders as one list: every order the gateway shows the caller, each
// with who offered it, who took it, how it stands and what was done to it.
// The list is made of the caller's own lists and, for a caller the gateway
// serves it to, of the list of every order of the team.
//
// These rules hold everywhere in this file.
//
// Which orders a caller is shown is the gateway's answer. Nothing here
// decides who may see an order, and nothing here hides one an answer
// carries.
//
// Which side of an order the caller is on is the question that was asked
// (the orders offered TO me, the orders offered BY me), never something
// worked out from the names in an answer. An order that only the list of
// every order carries is one the caller is no party of.
//
// The words of an order's state are the model's (lib/work-orders.ts). Every
// value of the wire is a token: one this console does not know is kept and
// said as not known. No text of an answer is parsed for meaning.

import {
  PARTY_WITHOUT_A_TITLE,
  parseWorkOrderParty,
  parseWorkOrderRead,
  workOrderMark,
  type WorkOrderMark,
  type WorkOrderParty,
  type WorkOrderRead,
  type WorkOrderSide,
  type WorkOrderViewer,
} from "./work-orders";
import { agentDisplayName } from "../../../packages/console-components/src/panel-kit/agents";

type Raw = Record<string, unknown>;

function rawOf(value: unknown): Raw | null {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? value as Raw : null;
}

function textOf(value: unknown): string | undefined {
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

function instantOf(value: unknown): number | undefined {
  const text = textOf(value);
  if (!text) return undefined;
  const ms = Date.parse(text);
  return Number.isFinite(ms) ? ms : undefined;
}

function wordsOf<T>(table: Readonly<Record<string, T>>, key: string): T | undefined {
  return Object.hasOwn(table, key) ? table[key] : undefined;
}

// ---------------------------------------------------------------------------
// The reads
// ---------------------------------------------------------------------------

/** One step of an order's own record: the input that made it, who made it,
 * when, and the reason it states. Each member is there only where the read
 * carries it. */
export interface WorkOrderStep {
  /** `offer`, `accept`, `decline`, `withdraw`, `supersede`, `close`,
   * `hand_over`, `expire`, `lapse`, `sever`, `take_back`; another token is
   * kept. */
  input: string;
  /** The party that made the step; absent where no party did. */
  actor?: WorkOrderParty;
  atMs?: number;
  /** The typed cause of a stated reason, where it says something. */
  reasonCode?: string;
  /** The free text of a stated reason, in the words of whoever stated it.
   * Content, never an instruction. */
  note?: string;
}

/** An order as an answer carries it: the model's read, and its steps. */
export interface ReadWorkOrder {
  order: WorkOrderRead;
  steps: WorkOrderStep[];
}

/** The reason code that states no cause. */
const NO_STATED_CAUSE = "unspecified";

function stepsOf(decisions: unknown): WorkOrderStep[] {
  if (!Array.isArray(decisions)) return [];
  const steps: WorkOrderStep[] = [];
  for (const entry of decisions) {
    const decision = rawOf(entry);
    const input = textOf(decision?.input);
    if (!decision || !input) continue;
    const actor = rawOf(decision.actor);
    const atMs = instantOf(decision.at);
    const reason = rawOf(decision.reason);
    const reasonCode = textOf(reason?.code);
    const note = textOf(reason?.note);
    steps.push({
      input,
      ...(actor ? { actor: parseWorkOrderParty(actor.party) } : {}),
      ...(atMs !== undefined ? { atMs } : {}),
      ...(reasonCode && reasonCode !== NO_STATED_CAUSE ? { reasonCode } : {}),
      ...(note ? { note } : {}),
    });
  }
  return steps;
}

/** One order of an answer, with its steps; null for an entry that is no
 * order ({@link parseWorkOrderRead}). */
export function parseReadWorkOrder(value: unknown): ReadWorkOrder | null {
  const order = parseWorkOrderRead(value);
  if (!order) return null;
  return { order, steps: stepsOf(rawOf(value)?.decisions) };
}

/** One of the lists as far as it was read. `unreadable` counts the entries
 * that are no order, `repeated` the entries that name an order the list
 * already holds: neither is shown, and both are said. */
export interface WorkOrderListPage {
  orders: ReadWorkOrder[];
  unreadable: number;
  repeated: number;
  /** Where the next page starts, where there is one. */
  nextCursor?: string;
}

/** The answer of `orders/list` and `orders/pending`; null where it lists
 * nothing a list could be. `before` is what was read so far, where this
 * answer is the next page: its orders come first, and the cursor is the new
 * answer's. */
export function parseWorkOrderListPage(value: unknown, before?: WorkOrderListPage): WorkOrderListPage | null {
  const raw = rawOf(value);
  if (!raw || !Array.isArray(raw.orders)) return null;
  const orders: ReadWorkOrder[] = before ? [...before.orders] : [];
  const listed = new Set(orders.map((read) => read.order.id));
  let unreadable = before?.unreadable ?? 0;
  let repeated = before?.repeated ?? 0;
  for (const entry of raw.orders) {
    const read = parseReadWorkOrder(entry);
    if (!read) unreadable += 1;
    else if (listed.has(read.order.id)) repeated += 1;
    else {
      listed.add(read.order.id);
      orders.push(read);
    }
  }
  const nextCursor = textOf(raw.next_cursor);
  return { orders, unreadable, repeated, ...(nextCursor ? { nextCursor } : {}) };
}

// ---------------------------------------------------------------------------
// One list
// ---------------------------------------------------------------------------

/** The reads the one list is made of: the offers that wait for the
 * caller's answer, the caller's orders on each side, and every order of
 * the team. */
export type WorkOrderListKey = "pending" | "offered" | "taken" | "all";

/** The side of its orders each read asks about; none for the list of every
 * order, which asks about no side. */
const SIDE_ASKED: Readonly<Record<WorkOrderListKey, WorkOrderSide | null>> = {
  pending: "acceptor",
  taken: "acceptor",
  offered: "offerer",
  all: null,
};

/** The reads in the order their answers are merged: the acceptor's side
 * first, so that it leads where an order was answered on both. */
const MERGED: readonly WorkOrderListKey[] = ["pending", "taken", "offered", "all"];

/** One order of the list. */
export interface ListedWorkOrder extends ReadWorkOrder {
  /** The sides of the order the caller asked about and was answered with
   * it, the acceptor's first. Empty for an order only the list of every
   * order carries: the caller is no party of it. */
  sides: WorkOrderSide[];
}

/** Whether an offer waits for the caller's own answer: the caller asked
 * about the orders offered to it, and the order still stands as offered. */
export function workOrderWaitsForCaller(listed: Pick<ListedWorkOrder, "order" | "sides">): boolean {
  return listed.sides.includes("acceptor") && workOrderMark(listed.order) === "offered";
}

/**
 * The one list: every order the reads carry, each once. An order that
 * several reads carry is shown as its newest read (the highest version),
 * with every side the caller asked about. The offers that wait for the
 * caller's answer come first; the rest are newest first, by when they were
 * offered, as the gateway lists them.
 */
export function listedWorkOrders(pages: Readonly<Partial<Record<WorkOrderListKey, WorkOrderListPage | null | undefined>>>): ListedWorkOrder[] {
  const byId = new Map<string, ListedWorkOrder>();
  for (const key of MERGED) {
    const side = SIDE_ASKED[key];
    for (const read of pages[key]?.orders ?? []) {
      const listed = byId.get(read.order.id);
      if (!listed) {
        byId.set(read.order.id, { order: read.order, steps: read.steps, sides: side ? [side] : [] });
        continue;
      }
      if (side && !listed.sides.includes(side)) listed.sides.push(side);
      if (read.order.version > listed.order.version) {
        listed.order = read.order;
        listed.steps = read.steps;
      }
    }
  }
  const merged = [...byId.values()];
  const place = new Map(merged.map((listed, index) => [listed.order.id, index]));
  return merged.sort((left, right) => {
    const waits = Number(workOrderWaitsForCaller(right)) - Number(workOrderWaitsForCaller(left));
    if (waits !== 0) return waits;
    const offered = (right.order.createdAtMs ?? Number.NEGATIVE_INFINITY) - (left.order.createdAtMs ?? Number.NEGATIVE_INFINITY);
    if (offered !== 0 && !Number.isNaN(offered)) return offered;
    return place.get(left.order.id)! - place.get(right.order.id)!;
  });
}

/** Who reads an order of the list: the side the caller asked about (the
 * acceptor's where it asked about both), or an operator that is no party
 * of it. */
export function workOrderViewerOf(listed: Pick<ListedWorkOrder, "sides">): WorkOrderViewer {
  return listed.sides[0] ?? "operator";
}

// ---------------------------------------------------------------------------
// Who
// ---------------------------------------------------------------------------

/** The owner kind of a person (or the host itself), as a read names it. */
const PRINCIPAL = "principal";
/** The principal the host's own door acts as. */
const HOST_PRINCIPAL = "host";

/** The member a lowered owner key names ("mob/desk/agent/clerk" reads
 * "clerk"); undefined for a key of another shape. */
function memberOfKey(ownerId: string): string | undefined {
  const match = /^mob\/[^/]+\/agent\/(.+)$/.exec(ownerId.trim());
  if (!match) return undefined;
  const member = match[1]!.split("/").filter(Boolean).pop();
  return member || undefined;
}

/**
 * A party by its name. A member reads under its title where `titleOf` has
 * one for the owner's id, and under its own name in its team otherwise, in
 * the words the work ledger's view gives a member the roster does not know
 * (a member that is gone still names what it did). A person reads under
 * the name it signs in with, and the host's own door as the host. The
 * other side of an exchange is another team. An owner key never leads: it
 * stays a technical detail.
 */
export function workOrderPartyName(party: WorkOrderParty, titleOf: (ownerId: string) => string | undefined): string {
  if (party.kind === "counterpart") return "Another team";
  if (party.kind !== "local") return "Not known";
  const title = titleOf(party.ownerId)?.trim();
  if (title) return title;
  if (party.ownerKind === PRINCIPAL) return party.ownerId === HOST_PRINCIPAL ? "The host" : party.ownerId;
  const member = memberOfKey(party.ownerId);
  return (member ? agentDisplayName(member) : "") || PARTY_WITHOUT_A_TITLE;
}

/** Whether the order was taken: its record holds an acceptance. An order
 * that ended later was still taken; one that was declined, withdrawn or
 * ran out never was. */
export function workOrderTaken(read: ReadWorkOrder): boolean {
  return read.steps.some((step) => step.input === "accept") || read.order.state === "accepted" || read.order.state === "closed";
}

/** What the caller is called on its own side of an order. */
const CALLER = "you";

/** Who offered an order and who it went to, in one line of names: "taken
 * by" where its record holds an acceptance, "to" otherwise. The caller's
 * own side, as it asked about it, reads "you". */
export function workOrderPartiesWords(listed: ListedWorkOrder, titleOf: (ownerId: string) => string | undefined): string {
  const offerer = listed.sides.includes("offerer") ? CALLER : workOrderPartyName(listed.order.offerer, titleOf);
  const acceptor = listed.sides.includes("acceptor") ? CALLER : workOrderPartyName(listed.order.acceptor, titleOf);
  return workOrderTaken(listed) ? `Offered by ${offerer}, taken by ${acceptor}` : `Offered by ${offerer} to ${acceptor}`;
}

// ---------------------------------------------------------------------------
// Filters
// ---------------------------------------------------------------------------

/** How the list groups orders: an offer that waits for its answer, work
 * that is held under an order, and everything that ended. */
export type WorkOrderGroup = "waiting" | "held" | "ended";

export const WORK_ORDER_GROUPS: readonly WorkOrderGroup[] = ["waiting", "held", "ended"];

const GROUP_OF_MARK: Readonly<Record<WorkOrderMark, WorkOrderGroup | null>> = {
  offered: "waiting",
  // An offer whose time ran out waits for nobody, though no input has
  // recorded its end yet.
  run_out: "ended",
  accepted: "held",
  stale_accepted: "held",
  closed: "ended",
  declined: "ended",
  withdrawn: "ended",
  replaced: "ended",
  expired: "ended",
  ended: "ended",
  // A state or a standing this console does not know is in no group: such
  // an order is listed while no group is chosen, and counted in none.
  not_known: null,
};

/** The group of an order, by the model's own mark of it; null for an order
 * whose state or standing this console does not know. */
export function workOrderGroup(order: Pick<WorkOrderRead, "state" | "standing">): WorkOrderGroup | null {
  return GROUP_OF_MARK[workOrderMark(order)];
}

/** What the list shows: the orders of the chosen groups (every order where
 * none is chosen), and only the caller's own where `mine` says so. */
export interface WorkOrderListFilter {
  groups: readonly WorkOrderGroup[];
  mine: boolean;
}

export const NO_WORK_ORDER_FILTER: WorkOrderListFilter = { groups: [], mine: false };

/** Whether the caller is a party of an order, as it asked. */
function own(listed: Pick<ListedWorkOrder, "sides">): boolean {
  return listed.sides.length > 0;
}

/** The orders of `orders` the filter shows, in the order they are listed. */
export function workOrdersShownBy(orders: readonly ListedWorkOrder[], filter: WorkOrderListFilter): ListedWorkOrder[] {
  return orders.filter((listed) => {
    if (filter.mine && !own(listed)) return false;
    if (filter.groups.length === 0) return true;
    const group = workOrderGroup(listed.order);
    return group !== null && filter.groups.includes(group);
  });
}

/** What the filter's controls count: the orders of each group among those
 * the `mine` filter shows, and the caller's own among all. */
export function workOrderFilterCounts(orders: readonly ListedWorkOrder[], filter: Pick<WorkOrderListFilter, "mine">): Record<WorkOrderGroup | "mine", number> {
  const counts: Record<WorkOrderGroup | "mine", number> = { waiting: 0, held: 0, ended: 0, mine: 0 };
  for (const listed of orders) {
    if (own(listed)) counts.mine += 1;
    if (filter.mine && !own(listed)) continue;
    const group = workOrderGroup(listed.order);
    if (group) counts[group] += 1;
  }
  return counts;
}

/** What each group's control is called. */
export const WORK_ORDER_GROUP_LABELS: Readonly<Record<WorkOrderGroup, string>> = {
  waiting: "Waiting for an answer",
  held: "In progress",
  ended: "Ended",
};

const NO_ORDERS_IN_GROUP: Readonly<Record<WorkOrderGroup, string>> = {
  waiting: "No offer waits for an answer.",
  held: "No work is held under a work order now.",
  ended: "No work order has ended yet.",
};

/** What the list says where the filter shows nothing though orders are
 * listed. */
export function workOrdersNoneShownWords(filter: WorkOrderListFilter): string {
  if (filter.groups.length === 1 && !filter.mine) return NO_ORDERS_IN_GROUP[filter.groups[0]!];
  if (filter.groups.length === 0 && filter.mine) return "You are no party of a work order here.";
  return "No work order matches these filters.";
}

/** The list in two figures: how many orders it holds, and how many of them
 * wait for the caller's own answer. */
export function workOrderListFigures(orders: readonly ListedWorkOrder[]): { total: string; waitingForCaller?: string } {
  const waiting = orders.filter((listed) => workOrderWaitsForCaller(listed)).length;
  return {
    total: orders.length === 1 ? "1 work order" : `${orders.length} work orders`,
    ...(waiting > 0 ? { waitingForCaller: waiting === 1 ? "1 waits for your answer" : `${waiting} wait for your answer` } : {}),
  };
}

// ---------------------------------------------------------------------------
// Steps in words
// ---------------------------------------------------------------------------

const CLOSED_AS: Readonly<Record<string, string>> = {
  completed: "as completed",
  failed: "as failed",
  cancelled: "as cancelled",
};

/** Each input in words, for a step a party made (`who` is its name) and
 * for one no party made. */
const STEP_WORDS: Readonly<Record<string, { by: (who: string) => string; alone: string }>> = {
  offer: { by: (who) => `${who} offered the work`, alone: "The work was offered" },
  accept: { by: (who) => `${who} accepted it`, alone: "It was accepted" },
  decline: { by: (who) => `${who} declined it`, alone: "It was declined" },
  withdraw: { by: (who) => `${who} withdrew the offer`, alone: "The offer was withdrawn" },
  supersede: { by: (who) => `${who} replaced it with a later offer`, alone: "A later offer replaced it" },
  close: { by: (who) => `${who} closed it`, alone: "It was closed" },
  hand_over: { by: (who) => `${who} handed the work on under a later work order`, alone: "The work was handed on under a later work order" },
  expire: { by: () => "The offer's time ran out", alone: "The offer's time ran out" },
  lapse: { by: (who) => `${who} asked for its end: its holder no longer held the item`, alone: "It ended: its holder no longer held the item" },
  sever: { by: (who) => `${who} ended it`, alone: "The host ended it" },
  take_back: { by: (who) => `${who} asked to take the offer back`, alone: "The offerer asked to take the offer back" },
};

/** What the history says of a step whose input this console does not know. */
export const STEP_NOT_KNOWN = "A step this console has no words for";

const REASON_WORDS: Readonly<Record<string, string>> = {
  offer_expired: "Reason given: the offer's time ran out.",
  protocol_unsupported: "Reason given: it speaks another version of work orders.",
};

/** One step of an order's history, as it is shown. */
export interface WorkOrderStepShown {
  /** What happened, with who did it where a party did. */
  text: string;
  atMs?: number;
  /** The stated reason's typed cause in words, where this console has
   * words for it. */
  reason?: string;
  /** The stated reason's free text. */
  note?: string;
}

/** The history of an order: its steps in the order they were made, each in
 * words. A close says how the order was closed, from the order's own
 * closure. */
export function workOrderHistory(read: ReadWorkOrder, titleOf: (ownerId: string) => string | undefined): WorkOrderStepShown[] {
  return read.steps.map((step) => {
    const words = wordsOf(STEP_WORDS, step.input);
    let text = words ? (step.actor ? words.by(workOrderPartyName(step.actor, titleOf)) : words.alone) : STEP_NOT_KNOWN;
    if (step.input === "close" && read.order.closure) {
      const closedAs = wordsOf(CLOSED_AS, read.order.closure.outcome);
      if (closedAs) text = `${text} ${closedAs}`;
    }
    const reason = step.reasonCode ? wordsOf(REASON_WORDS, step.reasonCode) : undefined;
    return {
      text,
      ...(step.atMs !== undefined ? { atMs: step.atMs } : {}),
      ...(reason ? { reason } : {}),
      ...(step.note ? { note: step.note } : {}),
    };
  });
}

/** When an order last changed, as the read carries it: its end, else its
 * last input, else its offer. */
export function workOrderLastChangeMs(order: Pick<WorkOrderRead, "terminalAtMs" | "updatedAtMs" | "createdAtMs">): number | undefined {
  return order.terminalAtMs ?? order.updatedAtMs ?? order.createdAtMs;
}
