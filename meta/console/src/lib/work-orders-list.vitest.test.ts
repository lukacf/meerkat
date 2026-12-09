/**
 * The model of the one list of work orders: the reads it is made of, how
 * they are merged, who a party is called, how the list is filtered, and an
 * order's history in words.
 *
 * Every order here is written in this file, in the shape of Core's read of
 * an order for its reader. No row reads through a gateway.
 */
import { describe, expect, it } from "vitest";

import {
  NO_WORK_ORDER_FILTER,
  STEP_NOT_KNOWN,
  WORK_ORDER_GROUPS,
  WORK_ORDER_GROUP_LABELS,
  listedWorkOrders,
  parseReadWorkOrder,
  parseWorkOrderListPage,
  workOrderFilterCounts,
  workOrderGroup,
  workOrderHistory,
  workOrderLastChangeMs,
  workOrderListFigures,
  workOrderPartiesWords,
  workOrderPartyName,
  workOrderTaken,
  workOrderViewerOf,
  workOrderWaitsForCaller,
  workOrdersNoneShownWords,
  workOrdersShownBy,
  type ListedWorkOrder,
  type ReadWorkOrder,
  type WorkOrderListPage,
} from "./work-orders-list";
import type { WorkOrderSide } from "./work-orders";

type Wire = Record<string, unknown>;

const member = (name: string, seated = true): Wire => ({
  kind: "local",
  key: { kind: "agent", id: `mob/desk/agent/${name}` },
  ...(seated ? { seat: { mob_incarnation: "inc-1", member_generation: 1 } } : {}),
});
const person = (id: string): Wire => ({ kind: "local", key: { kind: "principal", id } });
const made = (input: string, by: Wire | null, at: string, more: Wire = {}): Wire => ({
  step: input === "offer" ? "offer" : input === "close" ? "closure" : "decision",
  input,
  ...(by ? { actor: { party: by, source: "mob_member" } } : {}),
  authority: { kind: "namespace_grant", realm_id: "realm", namespace: "desk" },
  order_version: 1,
  at,
  ...more,
});

/** An order between two members: offered, then accepted, then closed as
 * completed with a result. */
function wireOrder(members: Wire = {}): Wire {
  return {
    id: "order-1",
    realm_id: "realm",
    namespace: "desk",
    protocol: 1,
    version: 3,
    kind: "assign",
    offerer: member("liaison"),
    acceptor: member("clerk"),
    subject: { proposed: { title: "Count the vault", description: "Before the audit." } },
    terms: { note: "Thank you." },
    state: "closed",
    closure: { outcome: "completed", evidence: [{ kind: "item", evidence_id: "ev-1" }], result: "Counted: 42 boxes." },
    decisions: [
      made("offer", member("liaison"), "2030-12-31T10:00:00Z"),
      made("accept", member("clerk"), "2030-12-31T10:05:00Z"),
      made("close", member("clerk"), "2030-12-31T11:00:00Z"),
    ],
    created_at: "2030-12-31T10:00:00Z",
    updated_at: "2030-12-31T11:00:00Z",
    terminal_at: "2030-12-31T11:00:00Z",
    standing: "current",
    ...members,
  };
}

const read = (members: Wire = {}): ReadWorkOrder => {
  const order = parseReadWorkOrder(wireOrder(members));
  if (!order) throw new Error("the fixture is an order");
  return order;
};
const listed = (members: Wire = {}, sides: WorkOrderSide[] = []): ListedWorkOrder => ({ ...read(members), sides });
const page = (...orders: Wire[]): WorkOrderListPage => {
  const parsed = parseWorkOrderListPage({ orders, next_cursor: null });
  if (!parsed) throw new Error("the fixture is a page");
  return parsed;
};
/** An offer that still stands. */
const offer = (members: Wire = {}): Wire => wireOrder({ state: "offered", closure: undefined, decisions: [made("offer", member("liaison"), "2030-12-31T10:00:00Z")], terminal_at: undefined, ...members });

const TITLES: Record<string, string> = { "mob/desk/agent/liaison": "Liaison, front desk" };
const titleOf = (ownerId: string) => TITLES[ownerId];

describe("the reads the list is made of", () => {
  it("keeps each order with its steps: the input, who made it and when", () => {
    const order = read();
    expect(order.order.id).toBe("order-1");
    expect(order.steps).toEqual([
      { input: "offer", actor: { kind: "local", ownerKind: "agent", ownerId: "mob/desk/agent/liaison", seated: true }, atMs: Date.parse("2030-12-31T10:00:00Z") },
      { input: "accept", actor: { kind: "local", ownerKind: "agent", ownerId: "mob/desk/agent/clerk", seated: true }, atMs: Date.parse("2030-12-31T10:05:00Z") },
      { input: "close", actor: { kind: "local", ownerKind: "agent", ownerId: "mob/desk/agent/clerk", seated: true }, atMs: Date.parse("2030-12-31T11:00:00Z") },
    ]);
  });

  it("keeps a stated reason's cause and note, and no cause that says nothing", () => {
    const declined = read({
      state: "declined",
      closure: undefined,
      decisions: [
        made("offer", member("liaison"), "2030-12-31T10:00:00Z"),
        made("decline", member("clerk"), "2030-12-31T10:05:00Z", { reason: { code: "unspecified", note: "Not this desk's work." } }),
      ],
    });
    expect(declined.steps[1]).toEqual({
      input: "decline",
      actor: { kind: "local", ownerKind: "agent", ownerId: "mob/desk/agent/clerk", seated: true },
      atMs: Date.parse("2030-12-31T10:05:00Z"),
      note: "Not this desk's work.",
    });
    const ranOut = read({ state: "declined", closure: undefined, decisions: [made("decline", member("clerk"), "2030-12-31T10:05:00Z", { reason: { code: "offer_expired" } })] });
    expect(ranOut.steps[0]?.reasonCode).toBe("offer_expired");
  });

  it("skips a step without an input, and reads no steps from what is no list", () => {
    expect(read({ decisions: [{ at: "2030-12-31T10:00:00Z" }, null, "accept", made("offer", null, "not a time")] }).steps).toEqual([{ input: "offer" }]);
    expect(read({ decisions: "none" }).steps).toEqual([]);
    expect(read({ decisions: undefined }).steps).toEqual([]);
  });

  it("reads no order from an entry that is none", () => {
    for (const entry of [null, "order-1", { id: "order-1" }, wireOrder({ version: -1 }), wireOrder({ standing: undefined })]) expect(parseReadWorkOrder(entry)).toBeNull();
  });

  it("reads a page of orders, counts what is no order, and says where more begins", () => {
    const first = parseWorkOrderListPage({ orders: [wireOrder(), { id: "broken" }, wireOrder({ id: "order-2" }), "x"], next_cursor: "c-2" });
    expect(first?.orders.map((entry) => entry.order.id)).toEqual(["order-1", "order-2"]);
    expect(first?.unreadable).toBe(2);
    expect(first?.nextCursor).toBe("c-2");
    expect(first?.repeated).toBe(0);
    expect(parseWorkOrderListPage({ orders: [], next_cursor: null })).toEqual({ orders: [], unreadable: 0, repeated: 0 });
    for (const value of [null, undefined, "orders", {}, { orders: "none" }, []]) expect(parseWorkOrderListPage(value)).toBeNull();
  });

  it("lists an order once: an entry that names an order already listed is counted, not shown", () => {
    const once = parseWorkOrderListPage({ orders: [wireOrder(), wireOrder({ version: 9 }), wireOrder({ id: "order-2" }), wireOrder()] });
    expect(once?.orders.map((entry) => [entry.order.id, entry.order.version])).toEqual([["order-1", 3], ["order-2", 3]]);
    expect(once?.repeated).toBe(2);
    expect(once?.unreadable).toBe(0);
  });

  it("adds the next page to what was read: the earlier orders first, the counts summed, the cursor the new answer's", () => {
    const first = parseWorkOrderListPage({ orders: [wireOrder(), { id: "broken" }], next_cursor: "c-2" })!;
    const second = parseWorkOrderListPage({ orders: [wireOrder({ id: "order-2" }), wireOrder({ version: 8 }), "x"], next_cursor: "c-3" }, first)!;
    expect(second.orders.map((entry) => [entry.order.id, entry.order.version])).toEqual([["order-1", 3], ["order-2", 3]]);
    expect([second.unreadable, second.repeated, second.nextCursor]).toEqual([2, 1, "c-3"]);
    // The last page has no cursor: the list then says of none that there is more.
    const last = parseWorkOrderListPage({ orders: [wireOrder({ id: "order-3" })], next_cursor: null }, second)!;
    expect(last.orders.map((entry) => entry.order.id)).toEqual(["order-1", "order-2", "order-3"]);
    expect("nextCursor" in last).toBe(false);
    // What the earlier pages did not show is still counted.
    expect([last.unreadable, last.repeated]).toEqual([2, 1]);
    // What was read is not changed by the page added to it, and an answer that is no list adds nothing.
    expect(first.orders.map((entry) => entry.order.id)).toEqual(["order-1"]);
    expect(parseWorkOrderListPage({ orders: "none" }, first)).toBeNull();
  });
});

describe("the one list", () => {
  it("lists each order once, with the sides the caller asked about, the acceptor's first, and none for an order only the list of every order carries", () => {
    const orders = listedWorkOrders({
      pending: page(offer()),
      offered: page(offer(), offer({ id: "order-2" })),
      taken: page(offer()),
      all: page(offer(), offer({ id: "order-2" }), offer({ id: "order-3" })),
    });
    expect(orders.map((entry) => [entry.order.id, entry.sides])).toEqual([
      ["order-1", ["acceptor", "offerer"]],
      ["order-2", ["offerer"]],
      ["order-3", []],
    ]);
    expect(orders.map((entry) => workOrderViewerOf(entry))).toEqual(["acceptor", "offerer", "operator"]);
  });

  it("puts the offers that wait for the caller's answer first, and the rest newest first by when they were offered", () => {
    const orders = listedWorkOrders({
      pending: page(offer({ id: "waits", created_at: "2030-12-01T10:00:00Z" })),
      offered: page(offer({ id: "mine-old", created_at: "2030-12-02T10:00:00Z" })),
      all: page(
        offer({ id: "theirs-new", created_at: "2030-12-09T10:00:00Z" }),
        wireOrder({ id: "theirs-undated", created_at: undefined }),
        offer({ id: "theirs-mid", created_at: "2030-12-05T10:00:00Z" }),
        offer({ id: "waits", created_at: "2030-12-01T10:00:00Z" }),
      ),
    });
    expect(orders.map((entry) => entry.order.id)).toEqual(["waits", "theirs-new", "theirs-mid", "mine-old", "theirs-undated"]);
    // Only an offer the caller was asked for as its acceptor, and that still stands, waits for the caller.
    expect(orders.map((entry) => workOrderWaitsForCaller(entry))).toEqual([true, false, false, false, false]);
    expect(workOrderWaitsForCaller(listed({ state: "offered", closure: undefined, standing: "offer_expired_unobserved" }, ["acceptor"]))).toBe(false);
    expect(workOrderWaitsForCaller(listed({ state: "accepted", closure: undefined }, ["acceptor"]))).toBe(false);
    expect(workOrderWaitsForCaller(listed({ state: "offered", closure: undefined }, ["offerer"]))).toBe(false);
  });

  it("shows an order that several reads carry as its newest read, whichever read came first", () => {
    const newer = wireOrder({ version: 4 });
    const older = offer({ version: 2 });
    for (const pages of [{ taken: page(older), all: page(newer) }, { taken: page(newer), all: page(older) }]) {
      const [only] = listedWorkOrders(pages);
      expect([only?.order.version, only?.order.state, only?.steps.length, only?.sides]).toEqual([4, "closed", 3, ["acceptor"]]);
    }
  });

  it("lists nothing of a read that has no page", () => {
    expect(listedWorkOrders({})).toEqual([]);
    expect(listedWorkOrders({ pending: null, offered: undefined, taken: page(), all: page(offer()) }).map((entry) => entry.order.id)).toEqual(["order-1"]);
  });

  it("says the list in two figures", () => {
    expect(workOrderListFigures([])).toEqual({ total: "0 work orders" });
    expect(workOrderListFigures([listed()])).toEqual({ total: "1 work order" });
    const waits = listed({ id: "a", state: "offered", closure: undefined }, ["acceptor"]);
    expect(workOrderListFigures([waits, listed()])).toEqual({ total: "2 work orders", waitingForCaller: "1 waits for your answer" });
    expect(workOrderListFigures([waits, { ...waits, order: { ...waits.order, id: "b" } }]).waitingForCaller).toBe("2 wait for your answer");
  });
});

describe("who a party is called", () => {
  it("names a member by its title where the console has one, and by its own name otherwise", () => {
    const order = read();
    expect(workOrderPartyName(order.order.offerer, titleOf)).toBe("Liaison, front desk");
    expect(workOrderPartyName(order.order.acceptor, titleOf)).toBe("Clerk");
  });

  it("names a member of a nested team by its own name there", () => {
    const nested = read({ acceptor: { kind: "local", key: { kind: "agent", id: "mob/desk/agent/annex/teller" } } });
    expect(workOrderPartyName(nested.order.acceptor, titleOf)).toBe("Teller");
  });

  it("names a person by the name it signs in with, and the host's own door as the host", () => {
    expect(workOrderPartyName(read({ offerer: person("ana@example.test") }).order.offerer, titleOf)).toBe("ana@example.test");
    expect(workOrderPartyName(read({ offerer: person("host") }).order.offerer, titleOf)).toBe("The host");
    // A title the console has for a person leads, as for a member.
    expect(workOrderPartyName(read({ offerer: person("ana@example.test") }).order.offerer, () => " Ana Lima ")).toBe("Ana Lima");
  });

  it("never leads with an owner key it cannot read as a member or a person", () => {
    const other = read({ offerer: { kind: "local", key: { kind: "session", id: "0198-aaaa-bbbb" } } });
    expect(workOrderPartyName(other.order.offerer, titleOf)).toBe("Another party");
    expect(workOrderPartyName(read({ acceptor: { kind: "counterpart", exchange: "desk-to-vault", party_ref: "teller" } }).order.acceptor, titleOf)).toBe("Another team");
    expect(workOrderPartyName(read({ acceptor: { kind: "sideways" } }).order.acceptor, titleOf)).toBe("Not known");
  });

  it("says who offered an order and who took it, or who it was offered to", () => {
    expect(workOrderPartiesWords(listed(), titleOf)).toBe("Offered by Liaison, front desk, taken by Clerk");
    const waiting = listed({ state: "offered", closure: undefined, decisions: [made("offer", member("liaison"), "2030-12-31T10:00:00Z")] });
    expect(workOrderTaken(waiting)).toBe(false);
    expect(workOrderPartiesWords(waiting, titleOf)).toBe("Offered by Liaison, front desk to Clerk");
  });

  it("says the caller's own side as the caller, by the side it asked about and by nothing else", () => {
    expect(workOrderPartiesWords(listed({}, ["acceptor"]), titleOf)).toBe("Offered by Liaison, front desk, taken by you");
    expect(workOrderPartiesWords(listed({}, ["offerer"]), titleOf)).toBe("Offered by you, taken by Clerk");
    expect(workOrderPartiesWords(listed({ state: "offered", closure: undefined, decisions: [] }, ["acceptor"]), titleOf)).toBe("Offered by Liaison, front desk to you");
    // A party whose key is the caller's own is not read as the caller: no side was asked about.
    expect(workOrderPartiesWords(listed({ offerer: person("ana@example.test") }), () => undefined)).toBe("Offered by ana@example.test, taken by Clerk");
  });

  it("reads an order as taken where its record holds an acceptance, whatever became of it", () => {
    const lapsed = read({ state: "lapsed", closure: undefined });
    expect(workOrderTaken(lapsed)).toBe(true);
    const declined = read({ state: "declined", closure: undefined, decisions: [made("offer", member("liaison"), "2030-12-31T10:00:00Z"), made("decline", member("clerk"), "2030-12-31T10:05:00Z")] });
    expect(workOrderTaken(declined)).toBe(false);
  });
});

describe("how the list is filtered", () => {
  const waiting = listed({ id: "waiting", state: "offered", closure: undefined }, ["acceptor"]);
  const held = listed({ id: "held", state: "accepted", closure: undefined }, ["offerer"]);
  const stale = listed({ id: "stale", state: "accepted", standing: "holder_lapsed_unobserved", closure: undefined });
  const ranOut = listed({ id: "ran-out", state: "offered", standing: "offer_expired_unobserved", closure: undefined });
  const closed = listed({ id: "closed" });
  const declined = listed({ id: "declined", state: "declined", closure: undefined }, ["acceptor"]);
  const unknown = listed({ id: "unknown", state: "paused", closure: undefined });
  const all = [waiting, held, stale, ranOut, closed, declined, unknown];
  const ids = (orders: ListedWorkOrder[]) => orders.map((entry) => entry.order.id);

  it("puts each order in the group its state and standing say, and an order it cannot read in none", () => {
    expect(all.map((entry) => workOrderGroup(entry.order))).toEqual(["waiting", "held", "held", "ended", "ended", "ended", null]);
    expect(WORK_ORDER_GROUPS).toEqual(["waiting", "held", "ended"]);
    expect(WORK_ORDER_GROUPS.map((group) => WORK_ORDER_GROUP_LABELS[group])).toEqual(["Waiting for an answer", "In progress", "Ended"]);
  });

  it("shows every order under no filter, the orders of the chosen groups under one, and the caller's own under `mine`", () => {
    expect(ids(workOrdersShownBy(all, NO_WORK_ORDER_FILTER))).toEqual(["waiting", "held", "stale", "ran-out", "closed", "declined", "unknown"]);
    expect(ids(workOrdersShownBy(all, { groups: ["held"], mine: false }))).toEqual(["held", "stale"]);
    expect(ids(workOrdersShownBy(all, { groups: ["waiting", "ended"], mine: false }))).toEqual(["waiting", "ran-out", "closed", "declined"]);
    expect(ids(workOrdersShownBy(all, { groups: [], mine: true }))).toEqual(["waiting", "held", "declined"]);
    expect(ids(workOrdersShownBy(all, { groups: ["ended"], mine: true }))).toEqual(["declined"]);
    expect(workOrdersShownBy([closed], { groups: ["waiting"], mine: false })).toEqual([]);
  });

  it("counts the orders of each group among those `mine` shows, and the caller's own among all", () => {
    expect(workOrderFilterCounts(all, { mine: false })).toEqual({ waiting: 1, held: 2, ended: 3, mine: 3 });
    expect(workOrderFilterCounts(all, { mine: true })).toEqual({ waiting: 1, held: 1, ended: 1, mine: 3 });
    expect(workOrderFilterCounts([], { mine: false })).toEqual({ waiting: 0, held: 0, ended: 0, mine: 0 });
  });

  it("has a sentence for a filter that shows nothing", () => {
    expect(workOrdersNoneShownWords({ groups: ["waiting"], mine: false })).toBe("No offer waits for an answer.");
    expect(workOrdersNoneShownWords({ groups: ["held"], mine: false })).toBe("No work is held under a work order now.");
    expect(workOrdersNoneShownWords({ groups: ["ended"], mine: false })).toBe("No work order has ended yet.");
    expect(workOrdersNoneShownWords({ groups: [], mine: true })).toBe("You are no party of a work order here.");
    for (const filter of [{ groups: ["held"] as const, mine: true }, { groups: ["held", "ended"] as const, mine: false }]) {
      expect(workOrdersNoneShownWords(filter)).toBe("No work order matches these filters.");
    }
  });
});

describe("an order's history in words", () => {
  it("says each step with who made it, and how the order was closed", () => {
    expect(workOrderHistory(read(), titleOf)).toEqual([
      { text: "Liaison, front desk offered the work", atMs: Date.parse("2030-12-31T10:00:00Z") },
      { text: "Clerk accepted it", atMs: Date.parse("2030-12-31T10:05:00Z") },
      { text: "Clerk closed it as completed", atMs: Date.parse("2030-12-31T11:00:00Z") },
    ]);
  });

  it("says a stated reason: its cause in words, and its note as it was written", () => {
    const declined = read({
      state: "declined",
      closure: undefined,
      decisions: [made("decline", member("clerk"), "2030-12-31T10:05:00Z", { reason: { code: "offer_expired", note: "Too late for today." } })],
    });
    expect(workOrderHistory(declined, titleOf)).toEqual([
      { text: "Clerk declined it", atMs: Date.parse("2030-12-31T10:05:00Z"), reason: "Reason given: the offer's time ran out.", note: "Too late for today." },
    ]);
  });

  it("says a step no party made without a name, and a step it does not know in the one plain sentence", () => {
    const ended = read({
      state: "severed",
      closure: undefined,
      decisions: [made("sever", null, "2030-12-31T12:00:00Z"), made("expire", null, "2030-12-31T12:00:00Z"), made("reshuffle", member("clerk"), "2030-12-31T12:00:00Z")],
    });
    expect(workOrderHistory(ended, titleOf).map((step) => step.text)).toEqual(["The host ended it", "The offer's time ran out", STEP_NOT_KNOWN]);
  });

  it("does not say how an order was closed where its closure's outcome is no word it knows", () => {
    const odd = read({ closure: { outcome: "archived", evidence: [] } });
    expect(workOrderHistory(odd, titleOf).at(-1)?.text).toBe("Clerk closed it");
  });

  it("takes an order's last change from its end, else its last input, else its offer", () => {
    expect(workOrderLastChangeMs(read().order)).toBe(Date.parse("2030-12-31T11:00:00Z"));
    expect(workOrderLastChangeMs(read({ terminal_at: undefined, updated_at: "2030-12-31T10:30:00Z" }).order)).toBe(Date.parse("2030-12-31T10:30:00Z"));
    expect(workOrderLastChangeMs(read({ terminal_at: undefined, updated_at: undefined }).order)).toBe(Date.parse("2030-12-31T10:00:00Z"));
    expect(workOrderLastChangeMs(read({ terminal_at: undefined, updated_at: undefined, created_at: undefined }).order)).toBeUndefined();
  });
});
