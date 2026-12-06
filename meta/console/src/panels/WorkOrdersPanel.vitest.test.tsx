/**
 * The Work orders panel: the offers that wait for the caller, the caller's
 * own orders, and the form to offer work.
 *
 * EVERY ROW HERE IS A MOCK ROW. The panel runs over a scripted order door
 * written in this file, which answers in the shapes of the gateway's order
 * doors as they stand in code (Core's read of an order for its reader, the
 * outcome of a write, a refusal under its one code). The scripted identity
 * family (fixtures/scripted-identity-family.cjs) has no order door, so
 * nothing of it is used here. No row shows a read or a write through a
 * gateway.
 */
import React from "react";
import { cleanup, fireEvent, render, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { WORK_ORDER_REFUSED_CODE, type WorkOrderDoor, type WorkOrderWrite } from "../lib/work-orders";
import { WorkOrdersPanel, type WorkOrdersApi, type WorkOrdersAsked } from "./WorkOrdersPanel";

type Wire = Record<string, unknown>;

const UNTIL = "2031-01-01T10:00:00Z";

/** One order as Core's read writes it for its reader. */
function wireOrder(members: Wire = {}): Wire {
  return {
    id: "order-1",
    realm_id: "realm",
    namespace: "team",
    protocol: 1,
    version: 3,
    kind: "assign",
    offerer: { kind: "local", key: { kind: "principal", id: "ana@example.com" } },
    acceptor: { kind: "local", key: { kind: "agent", id: "mob/team/agent/scout" } },
    subject: { proposed: { title: "Review the release notes", description: "Before Friday." } },
    terms: { offer_expires_at: UNTIL, note: "Thank you." },
    state: "offered",
    created_at: "2030-12-31T10:00:00Z",
    updated_at: "2030-12-31T10:00:00Z",
    standing: "current",
    ...members,
  };
}

const ALL: WorkOrderDoor = { readOnly: false };

interface Script {
  door: WorkOrderDoor;
  /** What each list answers: a page's orders, an error to reject with, an
   * answer as it is, or a function of the cursor the read names. */
  pending: unknown;
  offered: unknown;
  taken: unknown;
  /** What the next write answers: an outcome, or an error to reject with. */
  next: { answer?: unknown; error?: unknown } | null;
  reads: WorkOrdersAsked[];
  /** The cursor each read named, beside `reads`. */
  cursors: (string | undefined)[];
  writes: { write: WorkOrderWrite; params: Wire }[];
}

function script(over: Partial<Script> = {}): Script {
  return { door: ALL, pending: [], offered: [], taken: [], next: null, reads: [], cursors: [], writes: [], ...over };
}

const refused = (kind: string, message = `refused: ${kind}`, more: Wire = {}) => ({ rpcError: { code: WORK_ORDER_REFUSED_CODE, message, data: { kind, ...more } } });
/** An error the gateway answered that is no refusal of the order service. */
const gatewayError = (code: number, kind?: string, message = "gateway error") => ({ rpcError: { code, message, ...(kind ? { data: { kind } } : {}) } });
const receipt = (outcome: string, state: string, orderId = "order-1") => ({ outcome, receipt: { order_id: orderId, step: "decision", order_version: 4, state } });
const committed = (state: string, orderId = "order-1") => receipt("committed", state, orderId);

function apiOf(of: Script): WorkOrdersApi {
  return {
    door: of.door,
    read: async (asked, cursor) => {
      of.reads.push(asked);
      of.cursors.push(cursor);
      const list = asked.list === "pending" ? of.pending : asked.side === "offerer" ? of.offered : of.taken;
      if (typeof list === "function") return (list as (cursor?: string) => unknown)(cursor);
      if (Array.isArray(list)) return { orders: list, next_cursor: null };
      if (list && typeof list === "object" && "reject" in list) throw (list as { reject: unknown }).reject;
      return list;
    },
    send: async (write, params) => {
      of.writes.push({ write, params: JSON.parse(JSON.stringify(params)) as Wire });
      const next = of.next ?? { answer: committed("accepted") };
      of.next = null;
      if (next.error !== undefined) throw next.error;
      return next.answer;
    },
  };
}

const MEMBERS = [{ name: "scout", title: "Scout, the reviewer" }, { name: "ranger", title: "Ranger" }];
let keys = 0;

async function shown(of: Script, props: Partial<React.ComponentProps<typeof WorkOrdersPanel>> = {}) {
  keys = 0;
  const view = render(
    <WorkOrdersPanel
      api={apiOf(of)}
      members={MEMBERS}
      memberTitle={(id) => ({ "mob/team/agent/scout": "Scout, the reviewer", "ana@example.com": "Ana Lima" } as Record<string, string>)[id]}
      itemTitle={(id) => (id === "item-7" ? "Ship the fix" : undefined)}
      now={() => Date.parse("2030-12-31T12:00:00Z")}
      newKey={() => `key-${(keys += 1)}`}
      actKeys={new Map()}
      {...props}
    />,
  );
  await waitFor(() => expect(view.container.querySelector("[data-testid^='work-orders-loading:']")).toBeNull());
  return view;
}

type View = ReturnType<typeof render>;

const rowOf = (view: View, at: string) => view.getByTestId(`work-order:${at}`);
const actionsOf = (row: HTMLElement) => [...row.querySelectorAll("[data-testid^='work-order-action:']")].map((button) => button.textContent);
const saidAt = async (view: View, at: string) => (await view.findByTestId(`work-order-said-text:${at}`)).textContent;
const keysOf = (of: Script) => of.writes.map((sent) => sent.params.operation_key);

/** Wait until the lists were read again after the last write and the rows
 * are back: three reads at the start, three after each write. */
async function settled(view: View, of: Script) {
  await waitFor(() => expect(of.reads).toHaveLength(3 + 3 * of.writes.length));
  await waitFor(() => expect(view.container.querySelector("[data-testid^='work-orders-loading:']")).toBeNull());
}

/** Press a control of a row once the lists are settled, and wait for the write it sends. */
async function press(view: View, of: Script, testId: string) {
  await settled(view, of);
  const sent = of.writes.length;
  fireEvent.click(await view.findByTestId(testId));
  await waitFor(() => expect(of.writes).toHaveLength(sent + 1));
}

const ACCEPT = "work-order-action:acceptor:order-1:accept";
const SEATED = { kind: "local", key: { kind: "agent", id: "mob/team/agent/scout" }, seat: { mob_incarnation: "inc-1", member_generation: 2 } };
const UNREAD = "The gateway's answer could not be read, so the console cannot say whether this was done. The work orders are being read again.";
const MISMATCH = "The gateway's answer is not the receipt of what was sent, so the console cannot say whether this was done. The work orders are being read again.";
const GATEWAY_ERROR = "The gateway answered an error. The console cannot say whether anything was changed. The work orders are being read again.";
const UNKNOWN_CODE = "The request was refused with an answer this console has no words for. It cannot say whether anything was changed. The work orders are being read again.";
const LEDGER_ERROR = "The host's work ledger answered an error. The console cannot say whether anything was changed. The work orders are being read again.";

afterEach(() => cleanup());

describe("mock: the operator's end of a work order by its id", () => {
  const OPERATOR: WorkOrderDoor = { readOnly: false, operator: true };
  /** A script whose read by id answers `one` (an order, or an error to reject with), and records the ids asked for. */
  function operatorApi(of: Script, one: () => unknown, asked: string[]) {
    return { ...apiOf(of), readOne: async (orderId: string) => { asked.push(orderId); const answer = one(); if (answer instanceof Error || (answer && typeof answer === "object" && "rpcError" in answer)) throw answer; return answer; } };
  }
  const readById = async (view: View, id: string) => {
    fireEvent.change(view.getByTestId("work-order-operator-id"), { target: { value: id } });
    fireEvent.submit(view.getByTestId("work-order-operator"));
    await waitFor(() => expect(view.queryByTestId("work-order-operator-loading")).toBeNull());
  };
  /** An order between two members; no note, so that every word of its row is the console's. */
  const foreign = (members: Wire = {}) => wireOrder({ id: "order-77", version: 6, state: "accepted", terms: {}, offerer: { kind: "local", key: { kind: "agent", id: "mob/team/agent/ranger" } }, acceptor: SEATED, ...members });

  it("mock: shows no operator form unless the door says the caller is an operator and the host serves the read", async () => {
    const asked: string[] = [];
    for (const door of [ALL, { readOnly: false, operator: "yes" }, { readOnly: true, operator: true }]) {
      const of = script({ door: door as unknown as WorkOrderDoor });
      const view = await shown(of, { api: operatorApi(of, () => foreign(), asked) });
      expect(view.queryByTestId("work-orders:operator"), JSON.stringify(door)).toBeNull();
      view.unmount();
    }
    // The door says so, but the host of the panel serves no read by id: no form either.
    const without = await shown(script({ door: OPERATOR }));
    expect(without.queryByTestId("work-orders:operator")).toBeNull();
    expect(asked).toEqual([]);
  });

  it("mock: reads one order by its id, shows both parties and no 'you', and ends it only after the second step, naming the version that was read", async () => {
    const asked: string[] = [];
    let one: unknown = foreign({ standing: "holder_lapsed_unobserved" });
    const of = script({ door: OPERATOR, next: { answer: receipt("committed", "lapsed", "order-77") } });
    const view = await shown(of, { api: operatorApi(of, () => one, asked) });
    expect(view.getByTestId("work-orders:operator")).toBeTruthy();
    // No id typed: nothing is read.
    expect((view.getByTestId("work-order-operator-read") as HTMLButtonElement).disabled).toBe(true);
    await readById(view, "  order-77 ");
    expect(asked).toEqual(["order-77"]);
    const row = view.getByTestId("work-order:operator:order-77");
    expect([...row.querySelectorAll(".work-orders__party-label")].map((label) => label.textContent)).toEqual(["Offered by", "Offered to"]);
    expect(row.textContent).not.toMatch(/\b[Yy]ou(r)?\b/);
    expect(actionsOf(row)).toEqual(["End this work order"]);
    // The first click sends nothing; the second step does, with the version the read by id gave.
    fireEvent.click(view.getByTestId("work-order-action:operator:order-77:sever"));
    expect(of.writes).toEqual([]);
    expect(view.getByTestId("work-order-sever-words:operator:order-77").textContent).toBe("Ending a work order cannot be taken back.");
    one = foreign({ state: "lapsed", version: 7 });
    await press(view, of, "work-order-sever-send:operator:order-77");
    expect(of.writes[0]).toEqual({ write: "sever", params: { order_id: "order-77", expected_version: 6, operation_key: "key-1" } });
    expect(await saidAt(view, "operator:order-77")).toBe("The work order is ended: its holder held the item no longer.");
    // After the answer the order is read by its id again, and the lists too; the ended order offers nothing.
    await waitFor(() => expect(asked).toEqual(["order-77", "order-77"]));
    await settled(view, of);
    await waitFor(() => expect(view.getByTestId("work-order-no-action:operator:order-77").textContent)
      .toBe("Nothing can be ended for this work order as it reads: only an accepted work order whose holder is gone is ended here."));
    // What was said of it stays in the operator's form, not among the answers of orders that left the lists.
    expect(view.queryByTestId("work-orders-said-unlisted")).toBeNull();
  });

  it("mock: asks the host about an order that reads as current, without inferring a cause from the refusal", async () => {
    const asked: string[] = [];
    const of = script({ door: OPERATOR, next: { error: refused("order_state_mismatch", "work order order-77 is accepted") } });
    const view = await shown(of, { api: operatorApi(of, () => foreign(), asked) });
    await readById(view, "order-77");
    expect(actionsOf(view.getByTestId("work-order:operator:order-77"))).toEqual(["End it if the holder is gone"]);
    expect(view.getByTestId("work-order-action-hint:operator:order-77:sever").textContent)
      .toBe("Ask the host to check the holder. It decides from the seat and item as they stand now.");
    fireEvent.click(view.getByTestId("work-order-action:operator:order-77:sever"));
    expect(view.getByTestId("work-order-sever-send:operator:order-77").textContent).toBe("Ask the host to end it");
    await press(view, of, "work-order-sever-send:operator:order-77");
    expect(await saidAt(view, "operator:order-77")).toBe("The work order is not in the state this needs, so this was not taken. The work orders are being read again: see how it stands now.");
    await settled(view, of);
  });

  it("mock: says an id the host shows no order for, an answer that is another order, and an order that offers no end", async () => {
    const asked: string[] = [];
    let one: unknown = refused("order_not_found", "work order order-0 was not found");
    const of = script({ door: OPERATOR });
    const view = await shown(of, { api: operatorApi(of, () => one, asked) });
    await readById(view, "order-0");
    expect(view.getByTestId("work-order-operator-refused-text").textContent).toBe("The host shows no work order for this id: none has it, or it is not one you may read.");
    expect(view.queryByTestId("work-order:operator:order-0")).toBeNull();
    // An answer that is the read of another order is no answer to this id: nothing is shown, nothing can be ended.
    one = foreign();
    await readById(view, "order-78");
    expect(view.getByTestId("work-order-operator-unread").textContent).toBe("This work order could not be read.");
    expect(view.container.querySelector("[data-testid^='work-order:operator:']")).toBeNull();
    one = new Error("timed out");
    await readById(view, "order-77");
    expect(view.getByTestId("work-order-operator-unread")).toBeTruthy();
    // An offered order: read and shown, and nothing to end.
    one = foreign({ state: "offered" });
    await readById(view, "order-77");
    expect(actionsOf(view.getByTestId("work-order:operator:order-77"))).toEqual([]);
    expect(view.getByTestId("work-order-no-action:operator:order-77")).toBeTruthy();
    expect(of.writes).toEqual([]);
  });
});

describe("mock: the lists of the Work orders panel", () => {
  it("renders the delivery answer and the holder's result as text", async () => {
    const other = { kind: "counterpart", exchange: "reviews" };
    const result = "<b>Three checks complete.</b>";
    const view = await shown(script({ offered: [
      wireOrder({ id: "waiting", acceptor: other, carried: "not_yet" }),
      wireOrder({ id: "finished", acceptor: other, state: "closed", closure: { outcome: "completed", result } }),
    ] }));
    expect(rowOf(view, "offerer:waiting").textContent).toContain("The other team has not received the offer yet.");
    const row = rowOf(view, "offerer:finished");
    expect(row.textContent).toContain(`Result from the holder: ${result}`);
    expect(row.querySelector("b")).toBeNull();
  });
  it("mock: asks for the caller's own sides, and takes which side it is on from the question", async () => {
    const of = script({ pending: [wireOrder()], offered: [wireOrder({ id: "order-2" })], taken: [wireOrder(), wireOrder({ id: "order-3", state: "accepted" })] });
    const view = await shown(of);
    expect(of.reads).toEqual([{ list: "pending", side: "acceptor" }, { list: "mine", side: "offerer" }, { list: "mine", side: "acceptor" }]);
    // The first page of each list: no cursor is named.
    expect(of.cursors).toEqual([undefined, undefined, undefined]);
    // The same order is the acceptor's where it was asked as one, and the offerer's where it was asked as the other.
    expect(within(view.getByTestId("work-orders:pending")).getByTestId("work-order:acceptor:order-1")).toBeTruthy();
    expect(within(view.getByTestId("work-orders:offered")).getByTestId("work-order:offerer:order-2")).toBeTruthy();
    // An offer that waits for the caller is shown once, where it waits.
    const taken = view.getByTestId("work-orders:taken");
    expect(within(taken).queryByTestId("work-order:acceptor:order-1")).toBeNull();
    expect(within(taken).getByTestId("work-order:acceptor:order-3")).toBeTruthy();
  });

  it("mock: shows a waiting offer by its title, the other party by title first, and the terms with the stated time", async () => {
    const view = await shown(script({ pending: [wireOrder()] }));
    const row = rowOf(view, "acceptor:order-1");
    expect(row.getAttribute("data-mark")).toBe("offered");
    expect(row.querySelector(".work-orders__title")?.textContent).toBe("Review the release notes");
    expect(within(row).getByTestId("work-order-state").textContent).toBe("Offered");
    expect(within(row).getByText("Before Friday.")).toBeTruthy();
    // The offerer by title; the id is a detail beside it.
    expect(row.querySelector(".work-orders__party-label")?.textContent).toBe("Offered by");
    expect(row.querySelector(".work-orders__party-name")?.textContent).toBe("Ana Lima");
    expect(row.querySelector(".work-orders__party .work-orders__id")?.getAttribute("title")).toBe("ana@example.com");
    expect(within(row).getByText("It waits for your answer.")).toBeTruthy();
    expect([...row.querySelectorAll(".work-orders__line")].some((line) => /^The offer stands until .+\.$/.test(line.textContent ?? ""))).toBe(true);
    expect(within(row).getByText("Note from the offerer: Thank you.")).toBeTruthy();
    expect(actionsOf(row)).toEqual(["Accept", "Decline"]);
  });

  it("mock: names the other party by a neutral word where it has no title: the id is a detail and never leads", async () => {
    const nameless = { kind: "local", key: { kind: "principal", id: "zed@example.com" } };
    const view = await shown(script({ pending: [wireOrder({ offerer: nameless })], offered: [wireOrder({ id: "order-2", acceptor: { kind: "local", key: { kind: "agent", id: "mob/team/agent/ghost" } } })] }));
    for (const [at, label, id] of [["acceptor:order-1", "Offered by", "zed@example.com"], ["offerer:order-2", "Offered to", "mob/team/agent/ghost"]]) {
      const row = rowOf(view, at);
      expect(row.querySelector(".work-orders__party-label")?.textContent).toBe(label);
      expect(row.querySelector(".work-orders__party-name")?.textContent).toBe("Another party");
      expect(row.querySelector(".work-orders__party-name")?.textContent).not.toContain(id);
      expect(row.querySelector(".work-orders__party .work-orders__id")?.getAttribute("title")).toBe(id);
    }
    // Both parties can be read, so the order can be accepted and withdrawn as any other.
    expect(actionsOf(rowOf(view, "acceptor:order-1"))).toEqual(["Accept", "Decline"]);
    expect(actionsOf(rowOf(view, "offerer:order-2"))).toEqual(["Withdraw"]);
  });

  it("mock: renders nothing the read does not carry", async () => {
    const bare = wireOrder({ terms: undefined, subject: { proposed: { title: "Tidy the backlog" } }, offerer: { kind: "guild" } });
    const view = await shown(script({ pending: [bare] }));
    const row = rowOf(view, "acceptor:order-1");
    const lines = [...row.querySelectorAll(".work-orders__line")].map((line) => line.textContent);
    expect(lines).toEqual([
      "You are asked to take on this work: accepting creates the item, with you as its holder.",
      "It waits for your answer.",
      // A party the console cannot read: the order cannot be accepted here.
      "This console cannot read what this work order asks or who its parties are, so it cannot be accepted here. It can be declined.",
    ]);
    expect(row.textContent).not.toMatch(/stands until|Note from|lasts/);
    // A party in a shape the console does not know is said so, with no id made up for it.
    expect(row.querySelector(".work-orders__party-name")?.textContent).toBe("Not known");
    expect(row.querySelector(".work-orders__party .work-orders__id")).toBeNull();
  });

  it("mock: says a list that was refused, one that could not be read, entries that are no order, and that there is more", async () => {
    const of = script({
      pending: { reject: refused("actor_required", "no actor is bound") },
      offered: { reject: new Error("timed out") },
      taken: { orders: [wireOrder({ id: "order-9", state: "accepted" }), { id: "broken" }], next_cursor: "c-2" },
    });
    const view = await shown(of);
    // A refused read is said without a word of any change; the gateway's text is a detail only.
    expect(view.getByTestId("work-orders-refused-text:pending").textContent).toBe("The host does not know who you are for work orders. Sign in, then read them again.");
    expect(view.getByTestId("work-orders-refused-details:pending").textContent).toContain("no actor is bound");
    expect(view.getByTestId("work-orders-unread:offered").textContent).toBe("These work orders could not be read.");
    expect(view.getByTestId("work-orders-unreadable:taken").textContent).toBe("1 work order of the answer could not be read and is not shown.");
    expect(within(view.getByTestId("work-orders:taken")).getByText("There are more than are shown here.")).toBeTruthy();
    expect(view.getByTestId("work-orders-more:taken").textContent).toBe("Show more");
    // A list that says of no more has no way to more.
    expect(view.queryByTestId("work-orders-more:pending")).toBeNull();
    // An answer that is no list is not read as an empty one.
    cleanup();
    const odd = await shown(script({ pending: { orders: "none" }, offered: { reject: gatewayError(-32030, "access_denied", "access denied: workgraph.view") } }));
    expect(odd.getByTestId("work-orders-unread:pending")).toBeTruthy();
    expect(odd.getByTestId("work-orders-refused-text:offered").textContent).toBe("The host's access settings do not let you see these work orders.");
    expect(odd.getByTestId("work-orders:offered").textContent).not.toMatch(/[Nn]othing was changed/);
    expect(within(odd.getByTestId("work-orders:taken")).getByText("No other work order was offered to you.")).toBeTruthy();
  });

  it("mock: shows a run-out offer, an out-of-date acceptance and a standing it does not know, each with no action", async () => {
    const of = script({
      pending: [wireOrder({ standing: "offer_expired_unobserved" }), wireOrder({ id: "order-2", standing: "holder_asleep" })],
      taken: [wireOrder({ id: "order-3", state: "accepted", standing: "holder_lapsed_unobserved" })],
    });
    const view = await shown(of);
    const ranOut = rowOf(view, "acceptor:order-1");
    expect([ranOut.getAttribute("data-mark"), within(ranOut).getByTestId("work-order-state").textContent]).toEqual(["run_out", "Run out"]);
    expect(ranOut.textContent).toMatch(/The offer's time ran out at .+\. It can no longer be accepted; no input has recorded that on the order yet\./);
    const unknown = rowOf(view, "acceptor:order-2");
    expect(within(unknown).getByTestId("work-order-state").textContent).toBe("Not known");
    const stale = rowOf(view, "acceptor:order-3");
    expect(within(stale).getByTestId("work-order-state").textContent).toBe("Accepted, out of date");
    for (const row of [ranOut, unknown, stale]) expect(actionsOf(row)).toEqual([]);
    expect(view.container.querySelector("[data-testid^='work-order-no-action:']")).toBeNull();
  });
});

describe("mock: the pages of a list", () => {
  /** The acceptor's list in two pages: the second repeats an order of the first. */
  const twoPages = (second: (cursor?: string) => unknown) => (cursor?: string) =>
    cursor === undefined ? { orders: [wireOrder({ id: "order-5", state: "accepted" }), { id: "broken" }], next_cursor: "c-2" } : second(cursor);

  it("mock: shows more by asking the same list from the answer's cursor, and adds the page to what is shown", async () => {
    const of = script({
      taken: twoPages(() => ({ orders: [wireOrder({ id: "order-6", state: "accepted" }), wireOrder({ id: "order-5", state: "closed" })], next_cursor: null })),
    });
    const view = await shown(of);
    const taken = view.getByTestId("work-orders:taken");
    expect([...taken.querySelectorAll("[data-testid^='work-order:']")].map((row) => row.getAttribute("data-testid"))).toEqual(["work-order:acceptor:order-5"]);
    expect(view.queryByTestId("work-orders-repeated:taken")).toBeNull();
    fireEvent.click(view.getByTestId("work-orders-more:taken"));
    await waitFor(() => expect(of.reads).toHaveLength(4));
    // The same question, from where the answer said the next page starts.
    expect(of.reads[3]).toEqual({ list: "mine", side: "acceptor" });
    expect(of.cursors[3]).toBe("c-2");
    await waitFor(() => expect(within(taken).queryByTestId("work-order:acceptor:order-6")).toBeTruthy());
    // The earlier order stays as it was shown; the entry that names it again is counted, not shown.
    expect([...taken.querySelectorAll("[data-testid^='work-order:']")].map((row) => row.getAttribute("data-testid"))).toEqual(["work-order:acceptor:order-5", "work-order:acceptor:order-6"]);
    expect(rowOf(view, "acceptor:order-5").getAttribute("data-mark")).toBe("accepted");
    expect(view.getByTestId("work-orders-repeated:taken").textContent).toBe("1 entry of the answer names a work order that is already listed; it is shown once.");
    // What the first page could not read is still said.
    expect(view.getByTestId("work-orders-unreadable:taken").textContent).toBe("1 work order of the answer could not be read and is not shown.");
    // The last page names no cursor: there is no more to show.
    expect(view.queryByTestId("work-orders-more:taken")).toBeNull();
    expect(taken.textContent).not.toContain("There are more than are shown here.");
  });

  it("mock: says a next page that could not be read, and keeps what is shown", async () => {
    for (const second of [() => { throw new Error("timed out"); }, () => ({ orders: "none" }), () => { throw refused("actor_required"); }]) {
      const of = script({ taken: twoPages(second) });
      const view = await shown(of);
      fireEvent.click(view.getByTestId("work-orders-more:taken"));
      expect((await view.findByTestId("work-orders-more-unread:taken")).textContent).toBe("The next work orders could not be read.");
      expect(within(view.getByTestId("work-orders:taken")).getByTestId("work-order:acceptor:order-5")).toBeTruthy();
      expect(view.getByTestId("work-orders-unreadable:taken").textContent).toBe("1 work order of the answer could not be read and is not shown.");
      // The way to the next page stays: it starts at the same cursor.
      fireEvent.click(view.getByTestId("work-orders-more:taken"));
      await waitFor(() => expect(of.reads).toHaveLength(5));
      expect(of.cursors.slice(3)).toEqual(["c-2", "c-2"]);
      cleanup();
    }
  });

  it("mock: shows one row for an order one answer lists twice, and says so", async () => {
    const view = await shown(script({ pending: [wireOrder(), wireOrder({ version: 7 }), wireOrder()] }));
    expect(view.container.querySelectorAll("[data-testid='work-order:acceptor:order-1']")).toHaveLength(1);
    expect(view.getByTestId("work-orders-repeated:pending").textContent).toBe("2 entries of the answer name work orders that are already listed; each is shown once.");
  });
});

describe("mock: the actions of a row", () => {
  it("mock: accepts with the version that was shown and the key of the act, says so, and reads the lists again", async () => {
    const of = script({ pending: [wireOrder()] });
    const view = await shown(of);
    of.pending = [];
    of.taken = [wireOrder({ state: "accepted", version: 4 })];
    fireEvent.click(view.getByTestId(ACCEPT));
    await waitFor(() => expect(of.writes).toHaveLength(1));
    expect(of.writes[0]).toEqual({ write: "accept", params: { order_id: "order-1", expected_version: 3, operation_key: "key-1" } });
    await waitFor(() => expect(of.reads).toHaveLength(6));
    expect(await saidAt(view, "acceptor:order-1")).toBe("Accepted. You hold the item under this work order.");
    // The order is now the caller's to close.
    const row = await view.findByTestId("work-order:acceptor:order-1");
    expect(actionsOf(row)).toEqual(["Close with evidence"]);
  });

  it("mock: declines with a note", async () => {
    const of = script({ pending: [wireOrder()], next: { answer: committed("declined") } });
    const view = await shown(of);
    fireEvent.click(view.getByTestId("work-order-action:acceptor:order-1:decline"));
    expect(of.writes).toEqual([]);
    fireEvent.change(view.getByTestId("work-order-decline-note:acceptor:order-1"), { target: { value: "Not this week." } });
    fireEvent.click(view.getByTestId("work-order-decline-send:acceptor:order-1"));
    await waitFor(() => expect(of.writes).toHaveLength(1));
    expect(of.writes[0]).toEqual({ write: "decline", params: { order_id: "order-1", expected_version: 3, operation_key: "key-1", reason: { code: "unspecified", note: "Not this week." } } });
    expect(await saidAt(view, "acceptor:order-1")).toBe("Declined.");
  });

  it("mock: closes with evidence named by its ids, and not as completed without any", async () => {
    const of = script({ taken: [wireOrder({ state: "accepted", version: 5 })], next: { answer: committed("closed") } });
    const view = await shown(of);
    fireEvent.click(view.getByTestId("work-order-action:acceptor:order-1:close"));
    // The field says what it takes: the ids of evidence recorded on the item.
    const form = view.getByTestId("work-order-close:acceptor:order-1");
    expect([...form.querySelectorAll("label > span")].map((label) => label.textContent)).toEqual([
      "How the work ended",
      "Ids of the evidence recorded on the item",
      "Result for the offerer (optional)",
    ]);
    expect(view.getByTestId("work-order-close-evidence:acceptor:order-1").getAttribute("placeholder")).toBe("One evidence id per line");
    const send = view.getByTestId("work-order-close-send:acceptor:order-1") as HTMLButtonElement;
    expect(send.disabled).toBe(true);
    const result = within(form).getByRole("textbox", { name: "Result for the offerer (optional)" });
    fireEvent.change(result, { target: { value: "Review finished." } });
    expect(send.disabled).toBe(true);
    fireEvent.click(send);
    expect(of.writes).toEqual([]);
    expect(view.getByTestId("work-order-close-problem:acceptor:order-1").textContent).toBe("Closing as completed needs evidence: name at least one piece of evidence recorded on the item.");
    fireEvent.change(result, { target: { value: "" } });
    fireEvent.change(view.getByTestId("work-order-close-evidence:acceptor:order-1"), { target: { value: "e1\ne2" } });
    expect((view.getByTestId("work-order-close-send:acceptor:order-1") as HTMLButtonElement).disabled).toBe(false);
    expect(view.queryByTestId("work-order-close-problem:acceptor:order-1")).toBeNull();
    fireEvent.click(view.getByTestId("work-order-close-send:acceptor:order-1"));
    await waitFor(() => expect(of.writes).toHaveLength(1));
    expect(of.writes[0]).toEqual({
      write: "close",
      params: { order_id: "order-1", expected_version: 5, operation_key: "key-1", outcome: "completed", evidence: [{ kind: "item", evidence_id: "e1" }, { kind: "item", evidence_id: "e2" }] },
    });
    expect(await saidAt(view, "acceptor:order-1")).toBe("The work order is closed.");
  });

  it("mock: withdraws an offer the caller made", async () => {
    const of = script({ offered: [wireOrder({ kind: "transfer", subject: { item: { item_id: "item-7", item_revision: 4 } }, version: 2 })], next: { answer: committed("withdrawn") } });
    const view = await shown(of);
    const row = rowOf(view, "offerer:order-1");
    // The item by its title; its id is a detail. The other party is the acceptor.
    expect(row.querySelector(".work-orders__title")?.textContent).toBe("Ship the fix");
    expect(row.querySelector(".work-orders__party-label")?.textContent).toBe("Offered to");
    expect(row.querySelector(".work-orders__party-name")?.textContent).toBe("Scout, the reviewer");
    expect(actionsOf(row)).toEqual(["Withdraw"]);
    expect(view.queryByTestId("work-order-withheld:offerer:order-1")).toBeNull();
    fireEvent.click(view.getByTestId("work-order-action:offerer:order-1:withdraw"));
    await waitFor(() => expect(of.writes).toHaveLength(1));
    expect(of.writes[0]).toEqual({ write: "withdraw", params: { order_id: "order-1", expected_version: 2, operation_key: "key-1" } });
    expect(await saidAt(view, "offerer:order-1")).toBe("Withdrawn. The offer no longer stands.");
  });

  it("mock: offers no withdrawal of an offer the other team decides, and says so", async () => {
    const abroad = { kind: "counterpart", exchange: "partners", generation: 2, party_ref: "x" };
    const of = script({ offered: [wireOrder({ acceptor: abroad }), wireOrder({ id: "order-2" })] });
    const view = await shown(of);
    expect(actionsOf(rowOf(view, "offerer:order-1"))).toEqual([]);
    expect(view.getByTestId("work-order-withheld:offerer:order-1").textContent).toBe("The other team decides this offer on its own side: it cannot be withdrawn here.");
    expect(rowOf(view, "offerer:order-1").querySelector(".work-orders__party-name")?.textContent).toBe("Another team, through a declared exchange");
    // An offer to this team's own member keeps its withdrawal.
    expect(actionsOf(rowOf(view, "offerer:order-2"))).toEqual(["Withdraw"]);
    expect(view.queryByTestId("work-order-withheld:offerer:order-2")).toBeNull();
    expect(of.writes).toEqual([]);
  });

  it("mock: offers no acceptance of an order it cannot read: declining stays, and the row says why", async () => {
    const WITHHELD = "This console cannot read what this work order asks or who its parties are, so it cannot be accepted here. It can be declined.";
    const unread = [wireOrder({ kind: "lend" }), wireOrder({ id: "order-2", subject: { bundle: ["a"] } }), wireOrder({ id: "order-3", offerer: { kind: "guild" } }), wireOrder({ id: "order-4" })];
    const of = script({ pending: unread, next: { answer: committed("declined", "order-2") } });
    const view = await shown(of);
    for (const id of ["order-1", "order-2", "order-3"]) {
      expect(actionsOf(rowOf(view, `acceptor:${id}`)), id).toEqual(["Decline"]);
      expect(view.getByTestId(`work-order-withheld:acceptor:${id}`).textContent, id).toBe(WITHHELD);
      expect(view.queryByTestId(`work-order-action:acceptor:${id}:accept`), id).toBeNull();
    }
    expect(rowOf(view, "acceptor:order-2").querySelector(".work-orders__title")?.textContent).toBe("Work this console cannot read");
    // An order it can read is accepted as ever.
    expect(actionsOf(rowOf(view, "acceptor:order-4"))).toEqual(["Accept", "Decline"]);
    expect(view.queryByTestId("work-order-withheld:acceptor:order-4")).toBeNull();
    // Declining it is a write like any other.
    fireEvent.click(view.getByTestId("work-order-action:acceptor:order-2:decline"));
    fireEvent.click(view.getByTestId("work-order-decline-send:acceptor:order-2"));
    await waitFor(() => expect(of.writes).toHaveLength(1));
    expect(of.writes[0]).toEqual({ write: "decline", params: { order_id: "order-2", expected_version: 3, operation_key: "key-1", reason: { code: "unspecified" } } });
    expect(await saidAt(view, "acceptor:order-2")).toBe("Declined.");
    // A read-only console says of itself that nothing can be changed, and no second line.
    cleanup();
    const quiet = await shown(script({ door: { readOnly: true }, pending: [wireOrder({ kind: "lend" })] }));
    expect(quiet.queryByTestId("work-order-withheld:acceptor:order-1")).toBeNull();
    expect(quiet.getByTestId("work-order-no-action:acceptor:order-1").textContent).toBe("This console is read-only. Work orders are shown as they are, and nothing can be changed here.");
  });

  it("mock: lets the offerer end an accepted order: plainly where the read says the holder holds the item no longer, as a question to the host where it cannot tell", async () => {
    const of = script({
      offered: [
        wireOrder({ state: "accepted", standing: "holder_lapsed_unobserved", version: 5 }),
        wireOrder({ id: "order-2", state: "accepted", acceptor: SEATED }),
        wireOrder({ id: "order-3", state: "accepted" }),
      ],
      taken: [wireOrder({ id: "order-4", state: "accepted", standing: "holder_lapsed_unobserved" })],
      next: { answer: committed("lapsed") },
    });
    const view = await shown(of);
    expect(actionsOf(rowOf(view, "offerer:order-1"))).toEqual(["End this work order"]);
    expect(view.queryByTestId("work-order-action-hint:offerer:order-1:sever")).toBeNull();
    expect(actionsOf(rowOf(view, "offerer:order-2"))).toEqual(["End it if the holder is gone"]);
    expect(view.getByTestId("work-order-action-hint:offerer:order-2:sever").textContent)
      .toBe("Ask the host to check the holder. It decides from the seat and item as they stand now.");
    // The read carries no seat for this holder: nothing is offered. The holder's own row never ends its order this way.
    expect(actionsOf(rowOf(view, "offerer:order-3"))).toEqual([]);
    expect(actionsOf(rowOf(view, "acceptor:order-4"))).toEqual([]);
    // Ending cannot be taken back: the first press sends nothing and asks again.
    fireEvent.click(view.getByTestId("work-order-action:offerer:order-1:sever"));
    expect(of.writes).toEqual([]);
    expect(within(view.getByTestId("work-order-sever:offerer:order-1")).getByText("Ending a work order cannot be taken back.")).toBeTruthy();
    // Cancel closes the second step, and still nothing was sent.
    fireEvent.click(within(view.getByTestId("work-order-sever:offerer:order-1")).getByText("Cancel"));
    expect(view.queryByTestId("work-order-sever:offerer:order-1")).toBeNull();
    expect(of.writes).toEqual([]);
    fireEvent.click(view.getByTestId("work-order-action:offerer:order-1:sever"));
    expect((view.getByTestId("work-order-sever-send:offerer:order-1")).textContent).toBe("End the work order");
    fireEvent.click(view.getByTestId("work-order-sever-send:offerer:order-1"));
    await waitFor(() => expect(of.writes).toHaveLength(1));
    expect(of.writes[0]).toEqual({ write: "sever", params: { order_id: "order-1", expected_version: 5, operation_key: "key-1" } });
    // The receipt says how it ended: here its holder held the item no longer.
    expect(await saidAt(view, "offerer:order-1")).toBe("The work order is ended: its holder held the item no longer.");
  });

  it("mock: says an end only where the receipt says the order ended", async () => {
    const of = script({ offered: [wireOrder({ state: "accepted", acceptor: SEATED })], next: { answer: committed("severed") } });
    const view = await shown(of);
    const end = async () => {
      await settled(view, of);
      fireEvent.click(await view.findByTestId("work-order-action:offerer:order-1:sever"));
      await press(view, of, "work-order-sever-send:offerer:order-1");
    };
    await end();
    expect(await saidAt(view, "offerer:order-1")).toBe("The work order is ended. The item is no longer held under it.");
    // An answer that does not say the order ended is not said as an end: a host that cannot tell ends nothing.
    of.next = { answer: committed("accepted") };
    await end();
    expect(await saidAt(view, "offerer:order-1")).toBe(MISMATCH);
    expect(view.getByTestId("work-order-said:offerer:order-1").getAttribute("role")).toBe("status");
    await settled(view, of);
  });

  it("mock: asks the host before the end of an order that reads as current, and reports the refusal without guessing what the host observed", async () => {
    const of = script({ offered: [wireOrder({ state: "accepted", acceptor: SEATED })], next: { error: refused("order_state_mismatch", "work order order-1 is accepted") } });
    const view = await shown(of);
    const SEND = "work-order-sever-send:offerer:order-1";
    fireEvent.click(view.getByTestId("work-order-action:offerer:order-1:sever"));
    expect(of.writes).toEqual([]);
    // The second step is a question to the host, not a promise.
    expect(view.getByTestId("work-order-sever-words:offerer:order-1").textContent)
      .toBe("The host will check whether this order can be ended. Ending it cannot be taken back.");
    expect(view.getByTestId(SEND).textContent).toBe("Ask the host to end it");
    await press(view, of, SEND);
    expect(await saidAt(view, "offerer:order-1")).toBe("The work order is not in the state this needs, so this was not taken. The work orders are being read again: see how it stands now.");
    await settled(view, of);
    expect(of.reads).toHaveLength(6);
    // The refusal names no cause. The lists are read again.
    of.next = { error: refused("authority_not_live", "the authority for this order input is not current") };
    fireEvent.click(await view.findByTestId("work-order-action:offerer:order-1:sever"));
    await press(view, of, SEND);
    expect(await saidAt(view, "offerer:order-1")).toBe("The host did not take this, and answers with the one answer it gives for several causes: it does not say which. Nothing was changed.");
    await settled(view, of);
    expect(of.reads).toHaveLength(9);
  });

  it("mock: says the plain sentences of an end the read itself called for: it states no cause the answer does not carry", async () => {
    const of = script({ offered: [wireOrder({ state: "accepted", standing: "holder_lapsed_unobserved" })], next: { error: refused("order_state_mismatch", "work order order-1 is lapsed") } });
    const view = await shown(of);
    const SEND = "work-order-sever-send:offerer:order-1";
    fireEvent.click(view.getByTestId("work-order-action:offerer:order-1:sever"));
    expect(view.getByTestId("work-order-sever-words:offerer:order-1").textContent).toBe("Ending a work order cannot be taken back.");
    expect(view.getByTestId(SEND).textContent).toBe("End the work order");
    await press(view, of, SEND);
    expect(await saidAt(view, "offerer:order-1")).toBe("The work order is not in the state this needs, so this was not taken. The work orders are being read again: see how it stands now.");
    await settled(view, of);
    of.next = { error: refused("authority_not_live", "the authority for this order input is not current") };
    fireEvent.click(await view.findByTestId("work-order-action:offerer:order-1:sever"));
    await press(view, of, SEND);
    expect(await saidAt(view, "offerer:order-1")).toBe("The host did not take this, and answers with the one answer it gives for several causes: it does not say which. Nothing was changed.");
    await settled(view, of);
  });

  it("mock: offers no end of an order held on the other side of an exchange, and says so", async () => {
    const view = await shown(script({ offered: [wireOrder({ state: "accepted", standing: "holder_lapsed_unobserved", acceptor: { kind: "counterpart", exchange: "x-1", generation: 1, party_ref: "p" } })] }));
    expect(actionsOf(rowOf(view, "offerer:order-1"))).toEqual([]);
    expect(view.getByTestId("work-order-withheld:offerer:order-1").textContent).toBe("This work order is held on the other side of an exchange: it cannot be ended here.");
  });

  it("mock: offers each side its own actions on a console that may write, and says nothing of the door", async () => {
    const view = await shown(script({ pending: [wireOrder()], offered: [wireOrder({ id: "order-2" })], taken: [wireOrder({ id: "order-3", state: "accepted" })] }));
    expect(actionsOf(rowOf(view, "acceptor:order-1"))).toEqual(["Accept", "Decline"]);
    expect(actionsOf(rowOf(view, "offerer:order-2"))).toEqual(["Withdraw"]);
    expect(actionsOf(rowOf(view, "acceptor:order-3"))).toEqual(["Close with evidence"]);
    expect(view.container.querySelectorAll("[data-testid^='work-order-no-action:']")).toHaveLength(0);
    expect(view.container.querySelectorAll("[data-testid^='work-order-withheld:']")).toHaveLength(0);
    expect(view.queryByTestId("work-order-offer-closed")).toBeNull();
    expect(view.getByTestId("work-order-offer")).toBeTruthy();
  });

  it("mock: offers no write where the caller may see work orders and not change them, and says that, not read-only", async () => {
    const of = script({ door: { readOnly: false, writes: false, operator: true }, pending: [wireOrder()], offered: [wireOrder({ id: "order-2" })], taken: [wireOrder({ id: "order-3", state: "accepted" })] });
    const view = await shown(of);
    expect(view.container.querySelectorAll("[data-testid^='work-order-action:']")).toHaveLength(0);
    const SAYS = "You can see work orders here, but the host's access settings do not let you change them.";
    for (const at of ["acceptor:order-1", "offerer:order-2", "acceptor:order-3"]) expect(view.getByTestId(`work-order-no-action:${at}`).textContent).toBe(SAYS);
    expect(view.queryByTestId("work-order-offer")).toBeNull();
    expect(view.getByTestId("work-order-offer-closed").textContent).toBe(SAYS);
    // No operator's form either: it ends orders, and this caller changes none.
    expect(view.queryByTestId("work-orders:operator")).toBeNull();
    expect(of.writes).toEqual([]);
  });

  it("mock: offers no write where the lists say there is no work ledger: the read's own sentence stands where the offer form would", async () => {
    const noLedger = { reject: gatewayError(-32041, "workgraph_unavailable", "workgraph is not configured on this runtime") };
    const SAYS = "This host has no shared work ledger set up, so it keeps no work orders.";
    const asked: string[] = [];
    const of = script({ door: { readOnly: false, operator: true }, pending: noLedger, offered: noLedger, taken: noLedger });
    const view = await shown(of, { api: { ...apiOf(of), readOne: async (orderId: string) => { asked.push(orderId); return wireOrder(); } } });
    for (const key of ["pending", "offered", "taken"]) expect(view.getByTestId(`work-orders-refused-text:${key}`).textContent).toBe(SAYS);
    expect(view.queryByTestId("work-order-offer")).toBeNull();
    expect(view.getByTestId("work-order-offer-closed").textContent).toBe(SAYS);
    // Nothing to end by an id either, though the door says the caller is an operator and the read by id is served.
    expect(view.queryByTestId("work-orders:operator")).toBeNull();
    expect(of.writes).toEqual([]);
    expect(asked).toEqual([]);
    view.unmount();
    // One list refused so is enough; any other refusal of a list leaves the form.
    const one = await shown(script({ pending: noLedger }));
    expect(one.queryByTestId("work-order-offer")).toBeNull();
    one.unmount();
    const denied = await shown(script({ pending: { reject: gatewayError(-32030, "access_denied") } }));
    expect(denied.getByTestId("work-order-offer")).toBeTruthy();
    expect(denied.queryByTestId("work-order-offer-closed")).toBeNull();
  });

  it("mock: offers no write on a read-only console: no action, no offer form", async () => {
    const READ_ONLY: WorkOrderDoor = { readOnly: true };
    const of = script({ door: READ_ONLY, pending: [wireOrder()], offered: [wireOrder({ id: "order-2" })], taken: [wireOrder({ id: "order-3", state: "accepted" })] });
    const view = await shown(of);
    expect(view.container.querySelectorAll("[data-testid^='work-order-action:']")).toHaveLength(0);
    const SAYS = "This console is read-only. Work orders are shown as they are, and nothing can be changed here.";
    for (const at of ["acceptor:order-1", "offerer:order-2", "acceptor:order-3"]) expect(view.getByTestId(`work-order-no-action:${at}`).textContent).toBe(SAYS);
    expect(view.queryByTestId("work-order-offer")).toBeNull();
    expect(view.getByTestId("work-order-offer-closed").textContent).toBe(SAYS);
    expect(of.writes).toEqual([]);
  });

  it("mock: offers no write where the door does not say the console may write, or is not there at all, and still shows the orders", async () => {
    const SAYS = "This console is read-only. Work orders are shown as they are, and nothing can be changed here.";
    for (const door of [{}, { readOnly: "false" }, undefined, null] as unknown as WorkOrderDoor[]) {
      const of = script({
        door,
        pending: [wireOrder()],
        offered: [wireOrder({ id: "order-2", state: "accepted", acceptor: SEATED }), wireOrder({ id: "order-3", state: "accepted", standing: "holder_lapsed_unobserved" })],
      });
      const view = await shown(of);
      // The orders are read and shown; nothing can be done to them, the end of an accepted order included.
      expect(rowOf(view, "acceptor:order-1").querySelector(".work-orders__title")?.textContent).toBe("Review the release notes");
      expect(view.container.querySelectorAll("[data-testid^='work-order-action:']")).toHaveLength(0);
      for (const at of ["acceptor:order-1", "offerer:order-2", "offerer:order-3"]) expect(view.getByTestId(`work-order-no-action:${at}`).textContent).toBe(SAYS);
      expect(view.queryByTestId("work-order-offer")).toBeNull();
      expect(view.getByTestId("work-order-offer-closed").textContent).toBe(SAYS);
      expect(of.writes).toEqual([]);
      cleanup();
    }
  });
});

describe("mock: the key of an act", () => {
  it("mock: keeps the key while the console does not know what came of the act, and sends the same act again under it", async () => {
    const unsettled: Array<[string, Script["next"], string]> = [
      ["no answer", { error: new Error("timed out") }, UNREAD],
      ["host could not confirm", { error: refused("authority_not_known") }, "The host could not confirm what this request depends on. Nothing was changed. You can try the same request again."],
      ["an answer that is no outcome", { answer: { outcome: "done" } }, UNREAD],
      ["a receipt of another order", { answer: committed("accepted", "order-2") }, MISMATCH],
      ["a receipt with a state the write does not lead to", { answer: committed("declined") }, MISMATCH],
      ["a gateway error it has no word of", { error: gatewayError(-32000, "internal") }, GATEWAY_ERROR],
      ["a method the door does not have", { error: gatewayError(-32601, undefined, "method not found") }, GATEWAY_ERROR],
      ["an error of the work ledger", { error: gatewayError(-32051, "workgraph_error", "disk") }, LEDGER_ERROR],
      ["a refusal code it does not know", { error: refused("order_paused") }, UNKNOWN_CODE],
    ];
    for (const [what, next, says] of unsettled) {
      const of = script({ pending: [wireOrder()], next });
      const view = await shown(of);
      await press(view, of, ACCEPT);
      expect(await saidAt(view, "acceptor:order-1"), what).toBe(says);
      // The same act again: the same key, so the door answers it as the request it already has.
      await press(view, of, ACCEPT);
      expect(keysOf(of), what).toEqual(["key-1", "key-1"]);
      expect(await saidAt(view, "acceptor:order-1"), what).toBe("Accepted. You hold the item under this work order.");
      // That answer settled the act: the next act has a new key.
      await press(view, of, ACCEPT);
      expect(keysOf(of), what).toEqual(["key-1", "key-1", "key-2"]);
      await settled(view, of);
      cleanup();
    }
  });

  it("mock: gives a new key to the act after every answer that settles one: an outcome, a repeat, a used key, a refusal it has a sentence for", async () => {
    const of = script({ pending: [wireOrder()] });
    const view = await shown(of);
    const settling: Array<[Script["next"], string]> = [
      [{ answer: receipt("replayed", "accepted") }, "This request was already taken before, and nothing was changed again. The work orders are being read again: see how it stands now."],
      [{ answer: { outcome: "conflict", input_key: "key-2", order_id: "order-1", step: "decision" } }, "The host already took another request under this request's key, so this one changed nothing. The work orders are being read again: see what stands, then send this again if it is still wanted."],
      [{ error: refused("not_intended_acceptor") }, "This work order was not offered to you. Nothing was changed."],
      [{ error: refused("authority_not_live") }, "The host did not take this, and answers with the one answer it gives for several causes: it does not say which. Nothing was changed."],
      [{ error: gatewayError(-32030, "access_denied") }, "The host's access settings do not allow you to do this with work orders. Nothing was changed."],
      [{ error: gatewayError(-32010, "read_only") }, "This console is read-only. Nothing was changed."],
      [{ error: gatewayError(-32602, undefined, "expected_version is required") }, "The gateway could not read the request as this console wrote it. Nothing was changed: reload the console, and tell the host's operator if it stays."],
      [{ answer: committed("accepted") }, "Accepted. You hold the item under this work order."],
    ];
    for (const [next, says] of settling) {
      of.next = next;
      await press(view, of, ACCEPT);
      expect(await saidAt(view, "acceptor:order-1")).toBe(says);
    }
    expect(keysOf(of)).toEqual(settling.map((_, index) => `key-${index + 1}`));
    await settled(view, of);
  });

  it("mock: keeps one key for each act: another order, and another action on the same order, have their own", async () => {
    const of = script({ pending: [wireOrder(), wireOrder({ id: "order-2" })], next: { error: new Error("timed out") } });
    const view = await shown(of);
    // An acceptance of the first order whose answer is lost keeps its key.
    await press(view, of, ACCEPT);
    // Another order is another act.
    of.next = { answer: committed("accepted", "order-2") };
    await press(view, of, "work-order-action:acceptor:order-2:accept");
    // Another action on the first order is another act too.
    of.next = { error: new Error("timed out") };
    await settled(view, of);
    fireEvent.click(await view.findByTestId("work-order-action:acceptor:order-1:decline"));
    await press(view, of, "work-order-decline-send:acceptor:order-1");
    // Each unanswered act is sent again under its own key.
    await press(view, of, ACCEPT);
    of.next = { answer: committed("declined") };
    await settled(view, of);
    fireEvent.click(await view.findByTestId("work-order-action:acceptor:order-1:decline"));
    await press(view, of, "work-order-decline-send:acceptor:order-1");
    expect(of.writes.map((sent) => [sent.write, sent.params.order_id, sent.params.operation_key])).toEqual([
      ["accept", "order-1", "key-1"],
      ["accept", "order-2", "key-2"],
      ["decline", "order-1", "key-3"],
      ["accept", "order-1", "key-1"],
      ["decline", "order-1", "key-3"],
    ]);
    await settled(view, of);
  });

  it("mock: keeps the key of an unanswered act outside the panel: a panel opened again sends the same act under the same key", async () => {
    const store = new Map<string, { key: string; content: string }>();
    const of = script({ pending: [wireOrder()], next: { error: new Error("timed out") } });
    const first = await shown(of, { actKeys: store });
    await press(first, of, ACCEPT);
    expect(await saidAt(first, "acceptor:order-1")).toBe(UNREAD);
    await settled(first, of);
    expect([...store.keys()]).toEqual(["acceptor:order-1:accept"]);
    first.unmount();
    // The panel is opened again with the caller's store: the lists are read from the start, and the act keeps its key.
    const again = script({ pending: [wireOrder()], next: { answer: receipt("replayed", "accepted", "order-1") } });
    const second = await shown(again, { actKeys: store });
    await press(second, again, ACCEPT);
    expect(again.writes[0]).toEqual(of.writes[0]);
    expect(again.writes[0].params.operation_key).toBe("key-1");
    await settled(second, again);
    // The door answered: the store holds nothing of the act any more.
    expect(store.size).toBe(0);
    second.unmount();
    // Another caller's store knows nothing of it: the same control is a new act there.
    const other = script({ pending: [wireOrder()], next: { error: new Error("timed out") } });
    const third = await shown(other, { actKeys: new Map() });
    await press(third, other, ACCEPT);
    expect(other.writes[0].params.operation_key).toBe("key-1");
    expect(store.size).toBe(0);
    await settled(third, other);
  });

  it("mock: gives a changed draft a key of its own: the same control with other content is another request", async () => {
    const of = script({ pending: [wireOrder()], next: { error: new Error("timed out") } });
    const view = await shown(of);
    const fill = (title: string) => {
      fireEvent.change(view.getByTestId("work-order-offer-title"), { target: { value: title } });
      fireEvent.change(view.getByTestId("work-order-offer-acceptor"), { target: { value: "scout" } });
    };
    const offer = async () => {
      await settled(view, of);
      const sent = of.writes.length;
      fireEvent.submit(view.getByTestId("work-order-offer"));
      await waitFor(() => expect(of.writes).toHaveLength(sent + 1));
    };
    // An offer whose answer was lost, then the SAME offer, then a changed one, then the changed one again.
    fill("Review the release notes");
    await offer();
    of.next = { error: new Error("timed out") };
    await offer();
    fill("Review the release notes and the changelog");
    of.next = { error: new Error("timed out") };
    await offer();
    of.next = { error: new Error("timed out") };
    await offer();
    expect(keysOf(of)).toEqual(["key-1", "key-1", "key-2", "key-2"]);
    expect(of.writes[2].params.subject).toEqual({ proposed: { title: "Review the release notes and the changelog" } });
    // A decline with another note is another request too.
    const decline = async (note: string) => {
      await settled(view, of);
      fireEvent.click(await view.findByTestId("work-order-action:acceptor:order-1:decline"));
      fireEvent.change(view.getByTestId("work-order-decline-note:acceptor:order-1"), { target: { value: note } });
      of.next = { error: new Error("timed out") };
      await press(view, of, "work-order-decline-send:acceptor:order-1");
    };
    await decline("Not this week.");
    await decline("Not this week.");
    await decline("Not this month.");
    expect(keysOf(of).slice(4)).toEqual(["key-3", "key-3", "key-4"]);
    await settled(view, of);
  });

  it("mock: sends an offer whose answer was lost again under the same key, and a new offer under a new one", async () => {
    const of = script({ next: { error: new Error("timed out") } });
    const view = await shown(of);
    const fill = (title: string) => {
      fireEvent.change(view.getByTestId("work-order-offer-title"), { target: { value: title } });
      fireEvent.change(view.getByTestId("work-order-offer-acceptor"), { target: { value: "scout" } });
    };
    const offer = async () => {
      await settled(view, of);
      const sent = of.writes.length;
      fireEvent.submit(view.getByTestId("work-order-offer"));
      await waitFor(() => expect(of.writes).toHaveLength(sent + 1));
    };
    fill("Review the release notes");
    await offer();
    expect(await saidAt(view, "offer")).toBe(UNREAD);
    // Nothing is known of the offer: the form keeps what was typed, and the same offer is the same request.
    expect((view.getByTestId("work-order-offer-title") as HTMLInputElement).value).toBe("Review the release notes");
    of.next = { answer: receipt("replayed", "offered", "order-9") };
    await offer();
    expect(of.writes[1]).toEqual(of.writes[0]);
    expect(of.writes[1].params.operation_key).toBe("key-1");
    await waitFor(() => expect((view.getByTestId("work-order-offer-title") as HTMLInputElement).value).toBe(""));
    // The offer was answered: the next offer is a new act.
    fill("Tidy the backlog");
    of.next = { answer: committed("offered", "order-10") };
    await offer();
    expect(keysOf(of)).toEqual(["key-1", "key-1", "key-2"]);
    await settled(view, of);
  });
});

describe("mock: what the panel says of an answer", () => {
  it("mock: says the one generic refusal in the sentence that guesses nothing, with the gateway's text as a detail only", async () => {
    const of = script({ next: { error: refused("authority_not_live", "the authority for this order input is not current") } });
    const view = await shown(of);
    fireEvent.change(view.getByTestId("work-order-offer-title"), { target: { value: "Review the release notes" } });
    fireEvent.change(view.getByTestId("work-order-offer-acceptor"), { target: { value: "scout" } });
    fireEvent.submit(view.getByTestId("work-order-offer"));
    expect(await saidAt(view, "offer")).toBe("The host did not take this, and answers with the one answer it gives for several causes: it does not say which. Nothing was changed.");
    expect(view.getByTestId("work-order-said:offer").getAttribute("role")).toBe("alert");
    expect(view.getByTestId("work-order-said-details:offer").textContent).toContain("the authority for this order input is not current");
    // The form keeps what was typed: nothing was offered.
    expect((view.getByTestId("work-order-offer-title") as HTMLInputElement).value).toBe("Review the release notes");
    await settled(view, of);
  });

  it("mock: says a value of the form the host did not take as the form's, with the host's text as the detail", async () => {
    const of = script({ next: { error: gatewayError(-32602, undefined, "the offer is invalid: the note is too long") } });
    const view = await shown(of);
    fireEvent.change(view.getByTestId("work-order-offer-title"), { target: { value: "Review the release notes" } });
    fireEvent.change(view.getByTestId("work-order-offer-acceptor"), { target: { value: "scout" } });
    fireEvent.submit(view.getByTestId("work-order-offer"));
    expect(await saidAt(view, "offer")).toBe("The host did not take a value of the form. Nothing was changed: the details say which value, so change it and send it again.");
    expect(view.getByTestId("work-order-said-details:offer").textContent).toContain("the offer is invalid: the note is too long");
    expect((view.getByTestId("work-order-offer-title") as HTMLInputElement).value).toBe("Review the release notes");
    await settled(view, of);
  });

  it("mock: reads the lists again after every answer and after no answer: an outcome, a refusal, an error of the gateway", async () => {
    const answers: Array<[string, Script["next"], string]> = [
      ["committed", { answer: committed("accepted") }, "Accepted. You hold the item under this work order."],
      ["replayed", { answer: receipt("replayed", "accepted") }, "This request was already taken before, and nothing was changed again. The work orders are being read again: see how it stands now."],
      ["conflict", { answer: { outcome: "conflict", input_key: "key-1", order_id: "order-1", step: "decision" } }, "The host already took another request under this request's key, so this one changed nothing. The work orders are being read again: see what stands, then send this again if it is still wanted."],
      ["a receipt of something else", { answer: committed("closed") }, MISMATCH],
      ["no answer", { error: new Error("timed out") }, UNREAD],
      ["an answer that is no outcome", { answer: "ok" }, UNREAD],
      ["stale_order_version", { error: refused("stale_order_version", "stale", { order_id: "order-1", expected: 3, current: 4 }) }, "The work order changed since it was shown here. Nothing was changed. The work orders are being read again: decide on what is shown then."],
      ["not_intended_acceptor", { error: refused("not_intended_acceptor") }, "This work order was not offered to you. Nothing was changed."],
      ["offer_expired", { error: refused("offer_expired") }, "The offer's time had run out, so this was not taken. The work orders are being read again: see how it stands now."],
      ["item_revision_moved", { error: refused("item_revision_moved") }, "The item changed since it was offered. Nothing was changed: it has to be offered again as it is now."],
      ["order_held", { error: refused("order_held") }, "The item is held under a work order, and changes only through it. Nothing was changed."],
      ["counterpart_decides", { error: refused("counterpart_decides") }, "This work order is decided on the other side of its exchange. Nothing was changed."],
      ["authority_not_live", { error: refused("authority_not_live") }, "The host did not take this, and answers with the one answer it gives for several causes: it does not say which. Nothing was changed."],
      ["a code it does not know", { error: refused("order_paused", "the offer of work order order-1 expired") }, UNKNOWN_CODE],
      ["access_denied", { error: gatewayError(-32030, "access_denied") }, "The host's access settings do not allow you to do this with work orders. Nothing was changed."],
      ["read_only", { error: gatewayError(-32010, "read_only") }, "This console is read-only. Nothing was changed."],
      ["workgraph_error", { error: gatewayError(-32051, "workgraph_error", "disk") }, LEDGER_ERROR],
      ["a gateway error it has no word of", { error: gatewayError(-32000) }, GATEWAY_ERROR],
      ["a method the door does not have", { error: gatewayError(-32601, undefined, "method not found") }, GATEWAY_ERROR],
    ];
    for (const [what, next, says] of answers) {
      const of = script({ pending: [wireOrder()], next });
      const view = await shown(of);
      expect(of.reads, what).toHaveLength(3);
      fireEvent.click(view.getByTestId(ACCEPT));
      await waitFor(() => expect(of.writes, what).toHaveLength(1));
      await waitFor(() => expect(of.reads, what).toHaveLength(6));
      expect(of.reads.slice(3), what).toEqual([{ list: "pending", side: "acceptor" }, { list: "mine", side: "offerer" }, { list: "mine", side: "acceptor" }]);
      expect(await saidAt(view, "acceptor:order-1"), what).toBe(says);
      cleanup();
    }
  });

  it("mock: says a stale version in its sentence; a refusal it does not know as what it cannot say; and reads the lists again after each", async () => {
    const of = script({ pending: [wireOrder()], next: { error: refused("stale_order_version", "stale", { order_id: "order-1", expected: 3, current: 4 }) } });
    const view = await shown(of);
    await press(view, of, ACCEPT);
    expect(await saidAt(view, "acceptor:order-1")).toBe("The work order changed since it was shown here. Nothing was changed. The work orders are being read again: decide on what is shown then.");
    await waitFor(() => expect(of.reads).toHaveLength(6));
    of.next = { error: refused("order_paused", "the offer of work order order-1 expired") };
    await press(view, of, ACCEPT);
    expect(await saidAt(view, "acceptor:order-1")).toBe(UNKNOWN_CODE);
    expect(view.getByTestId("work-order-said-details:acceptor:order-1").textContent).toContain("the offer of work order order-1 expired");
    await waitFor(() => expect(of.reads).toHaveLength(9));
    // The stale version settled the first act; the answer the console cannot read did not settle the second.
    await press(view, of, ACCEPT);
    expect(keysOf(of)).toEqual(["key-1", "key-2", "key-2"]);
    await settled(view, of);
  });

  it("mock: affirms nothing where the answer is lost or is no outcome, and reads the lists again", async () => {
    const of = script({ pending: [wireOrder()], next: { error: new Error("timed out") } });
    const view = await shown(of);
    await press(view, of, ACCEPT);
    expect(await saidAt(view, "acceptor:order-1")).toBe(UNREAD);
    expect(view.getByTestId("work-order-said:acceptor:order-1").getAttribute("role")).toBe("status");
    await waitFor(() => expect(of.reads).toHaveLength(6));
    of.next = { answer: { outcome: "done" } };
    await press(view, of, ACCEPT);
    expect(await saidAt(view, "acceptor:order-1")).toBe(UNREAD);
    await waitFor(() => expect(of.reads).toHaveLength(9));
    // A key used before for another request: said, and nothing affirmed as done.
    of.next = { answer: { outcome: "conflict", input_key: "key-1", order_id: "order-1", step: "decision" } };
    await press(view, of, ACCEPT);
    expect(await saidAt(view, "acceptor:order-1")).toBe("The host already took another request under this request's key, so this one changed nothing. The work orders are being read again: see what stands, then send this again if it is still wanted.");
    await waitFor(() => expect(of.reads).toHaveLength(12));
    // The act kept its key through the two answers the console could not read.
    expect(keysOf(of)).toEqual(["key-1", "key-1", "key-1"]);
  });

  it("mock: affirms nothing of a receipt that is not of what was sent: the offer form keeps its draft, and the lists are read again", async () => {
    const of = script({ next: { answer: committed("accepted", "order-9") } });
    const view = await shown(of);
    fireEvent.change(view.getByTestId("work-order-offer-title"), { target: { value: "Review the release notes" } });
    fireEvent.change(view.getByTestId("work-order-offer-acceptor"), { target: { value: "scout" } });
    fireEvent.submit(view.getByTestId("work-order-offer"));
    expect(await saidAt(view, "offer")).toBe(MISMATCH);
    expect(view.getByTestId("work-order-said:offer").getAttribute("role")).toBe("status");
    await settled(view, of);
    expect(of.reads).toHaveLength(6);
    // Nothing says the work was offered: the form keeps what was typed.
    expect((view.getByTestId("work-order-offer-title") as HTMLInputElement).value).toBe("Review the release notes");
    expect((view.getByTestId("work-order-offer-acceptor") as HTMLSelectElement).value).toBe("scout");
    // The same offer again is the same request.
    of.next = { answer: committed("offered", "order-9") };
    fireEvent.submit(view.getByTestId("work-order-offer"));
    await waitFor(() => expect(of.writes).toHaveLength(2));
    expect(of.writes[1]).toEqual(of.writes[0]);
    expect(await saidAt(view, "offer")).toBe("The work was offered. It waits for the acceptor's answer.");
    await waitFor(() => expect((view.getByTestId("work-order-offer-title") as HTMLInputElement).value).toBe(""));
    await settled(view, of);
  });

  it("mock: keeps what was said of an order whose row is no longer listed, until the lists are read again by hand", async () => {
    const of = script({ pending: [wireOrder()], taken: [wireOrder({ id: "order-2", state: "accepted" })], next: { error: refused("order_not_found", "no such work order") } });
    const view = await shown(of);
    expect(view.queryByTestId("work-orders-said-unlisted")).toBeNull();
    // The next read lists the order no longer.
    of.pending = [];
    await press(view, of, ACCEPT);
    await settled(view, of);
    expect(view.queryByTestId("work-order:acceptor:order-1")).toBeNull();
    const unlisted = await view.findByTestId("work-orders-said-unlisted");
    expect(within(unlisted).getByTestId("work-order-said-text:acceptor:order-1").textContent).toBe("The work order was not found, or you are no party of it. Nothing was changed.");
    expect(within(unlisted).getByTestId("work-order-said-details:acceptor:order-1").textContent).toContain("no such work order");
    // What is said of a row that is listed stays in its row.
    expect(within(unlisted).queryByTestId("work-order-said-text:acceptor:order-2")).toBeNull();
    // A person who reads again has seen it: it goes.
    fireEvent.click(view.getByTestId("work-orders-reread"));
    await waitFor(() => expect(of.reads).toHaveLength(9));
    await waitFor(() => expect(view.container.querySelector("[data-testid^='work-orders-loading:']")).toBeNull());
    expect(view.queryByTestId("work-orders-said-unlisted")).toBeNull();
    expect(view.queryByTestId("work-order-said-text:acceptor:order-1")).toBeNull();
  });

  it("mock: keeps what was said in the row while the row is listed, also when the lists are read again by hand", async () => {
    const of = script({ pending: [wireOrder()], next: { error: refused("not_intended_acceptor") } });
    const view = await shown(of);
    await press(view, of, ACCEPT);
    await settled(view, of);
    expect(within(rowOf(view, "acceptor:order-1")).getByTestId("work-order-said-text:acceptor:order-1").textContent).toBe("This work order was not offered to you. Nothing was changed.");
    expect(view.queryByTestId("work-orders-said-unlisted")).toBeNull();
    fireEvent.click(view.getByTestId("work-orders-reread"));
    await waitFor(() => expect(of.reads).toHaveLength(9));
    await waitFor(() => expect(view.container.querySelector("[data-testid^='work-orders-loading:']")).toBeNull());
    expect(within(rowOf(view, "acceptor:order-1")).getByTestId("work-order-said-text:acceptor:order-1").textContent).toBe("This work order was not offered to you. Nothing was changed.");
  });
});

describe("mock: the offer form", () => {
  it("mock: lists the members by title with the name as a detail, and offers new work with the terms it states", async () => {
    const of = script({ next: { answer: committed("offered", "order-9") } });
    const view = await shown(of);
    const picker = view.getByTestId("work-order-offer-acceptor") as HTMLSelectElement;
    expect([...picker.options].map((option) => [option.textContent, option.value])).toEqual([["Choose a member", ""], ["Scout, the reviewer", "scout"], ["Ranger", "ranger"]]);
    // With no item the caller holds, the form offers new work only.
    expect(view.queryByTestId("work-order-offer-kind")).toBeNull();
    fireEvent.change(view.getByTestId("work-order-offer-title"), { target: { value: "Review the release notes" } });
    fireEvent.change(picker, { target: { value: "scout" } });
    fireEvent.change(view.getByTestId("work-order-offer-until"), { target: { value: "2031-01-01T10:00" } });
    fireEvent.change(view.getByTestId("work-order-offer-note"), { target: { value: "Thank you." } });
    // The time the form states is said back as the instant, before the offer is sent.
    expect(view.getByTestId("work-order-offer-stated").textContent).toMatch(/^The offer stands until .+\. After that it can no longer be accepted\.$/);
    fireEvent.submit(view.getByTestId("work-order-offer"));
    await waitFor(() => expect(of.writes).toHaveLength(1));
    expect(of.writes[0]).toEqual({
      write: "offer",
      params: {
        operation_key: "key-1",
        kind: "assign",
        acceptor: { kind: "member", member: "scout" },
        subject: { proposed: { title: "Review the release notes" } },
        terms: { offer_expires_at: new Date("2031-01-01T10:00").toISOString(), note: "Thank you." },
      },
    });
    expect(await saidAt(view, "offer")).toBe("The work was offered. It waits for the acceptor's answer.");
    // The offer was made: the form is empty again.
    await waitFor(() => expect((view.getByTestId("work-order-offer-title") as HTMLInputElement).value).toBe(""));
  });

  it("mock: shows in the time field what the draft holds: empty after a sent offer, and the next offer states no time", async () => {
    const of = script({ next: { answer: committed("offered", "order-9") } });
    const view = await shown(of);
    const until = () => view.getByTestId("work-order-offer-until") as HTMLInputElement;
    const fill = (title: string) => {
      fireEvent.change(view.getByTestId("work-order-offer-title"), { target: { value: title } });
      fireEvent.change(view.getByTestId("work-order-offer-acceptor"), { target: { value: "scout" } });
    };
    fill("Review the release notes");
    fireEvent.change(until(), { target: { value: "2031-01-01T10:00" } });
    // The field shows what was typed, and the form says the instant back.
    expect(until().value).toBe("2031-01-01T10:00");
    expect(view.getByTestId("work-order-offer-stated")).toBeTruthy();
    fireEvent.submit(view.getByTestId("work-order-offer"));
    await waitFor(() => expect(of.writes).toHaveLength(1));
    expect((of.writes[0].params.terms as Wire).offer_expires_at).toBe(new Date("2031-01-01T10:00").toISOString());
    // The form was emptied: so was the time, on the screen as in the draft.
    await waitFor(() => expect(until().value).toBe(""));
    expect(view.queryByTestId("work-order-offer-stated")).toBeNull();
    await settled(view, of);
    fill("Tidy the backlog");
    of.next = { answer: committed("offered", "order-10") };
    fireEvent.submit(view.getByTestId("work-order-offer"));
    await waitFor(() => expect(of.writes).toHaveLength(2));
    expect(of.writes[1].params).toEqual({ operation_key: "key-2", kind: "assign", acceptor: { kind: "member", member: "scout" }, subject: { proposed: { title: "Tidy the backlog" } } });
    expect("terms" in of.writes[1].params).toBe(false);
    // A time that was typed and taken out again is no time.
    await settled(view, of);
    fireEvent.change(until(), { target: { value: "2031-01-01T10:00" } });
    fireEvent.change(until(), { target: { value: "" } });
    expect(until().value).toBe("");
    expect(view.queryByTestId("work-order-offer-stated")).toBeNull();
  });

  it("mock: says what is at fault field by field, and sends nothing", async () => {
    const of = script();
    const view = await shown(of);
    fireEvent.change(view.getByTestId("work-order-offer-until"), { target: { value: "2030-01-01T10:00" } });
    fireEvent.change(view.getByTestId("work-order-offer-lease"), { target: { value: "an hour" } });
    fireEvent.submit(view.getByTestId("work-order-offer"));
    expect(view.getByTestId("work-order-offer-error:acceptor").textContent).toBe("Choose who the work is offered to.");
    expect(view.getByTestId("work-order-offer-error:title").textContent).toBe("Say what the work is, in a title.");
    expect(view.getByTestId("work-order-offer-error:offer_expires_at").textContent).toBe("The time the offer stands until must be later than now.");
    expect(view.getByTestId("work-order-offer-error:holder_lease_seconds").textContent).toBe("The lease is a whole number of seconds, from 1 to 31536000 (365 days).");
    // A lease longer than the host takes is the form's fault too, before anything is sent.
    fireEvent.change(view.getByTestId("work-order-offer-lease"), { target: { value: "31536001" } });
    fireEvent.submit(view.getByTestId("work-order-offer"));
    expect(view.getByTestId("work-order-offer-error:holder_lease_seconds").textContent).toBe("The lease is a whole number of seconds, from 1 to 31536000 (365 days).");
    expect(of.writes).toEqual([]);
  });

  it("mock: hands over an item the caller holds, by its title, with the revision the form showed; a form that was at fault spent no key", async () => {
    const of = script({ next: { answer: committed("offered", "order-9") } });
    const view = await shown(of, { heldItems: [{ id: "item-7", title: "Ship the fix", revision: 4 }] });
    fireEvent.change(view.getByTestId("work-order-offer-kind"), { target: { value: "transfer" } });
    const items = view.getByTestId("work-order-offer-item") as HTMLSelectElement;
    expect([...items.options].map((option) => [option.textContent, option.value])).toEqual([["Choose an item", ""], ["Ship the fix", "item-7"]]);
    fireEvent.change(view.getByTestId("work-order-offer-acceptor"), { target: { value: "ranger" } });
    fireEvent.submit(view.getByTestId("work-order-offer"));
    expect(view.getByTestId("work-order-offer-error:item").textContent).toBe("Choose the item to hand over.");
    // The form was at fault twice: no request was built, so no key was made.
    fireEvent.submit(view.getByTestId("work-order-offer"));
    expect(of.writes).toEqual([]);
    fireEvent.change(items, { target: { value: "item-7" } });
    fireEvent.submit(view.getByTestId("work-order-offer"));
    await waitFor(() => expect(of.writes).toHaveLength(1));
    expect(of.writes[0].params).toEqual({ operation_key: "key-1", kind: "transfer", acceptor: { kind: "member", member: "ranger" }, subject: { item: { item_id: "item-7", item_revision: 4 } } });
    expect(keys).toBe(1);
  });

  it("mock: has no form, and sends nothing, where the door does not say the console may write", async () => {
    const of = script({ door: {} as unknown as WorkOrderDoor, pending: [wireOrder()] });
    const view = await shown(of);
    expect(view.queryByTestId("work-order-offer")).toBeNull();
    expect(view.getByTestId("work-order-offer-closed").textContent).toBe("This console is read-only. Work orders are shown as they are, and nothing can be changed here.");
    expect(view.container.querySelectorAll("[data-testid^='work-order-action:']")).toHaveLength(0);
    expect(of.writes).toEqual([]);
  });
});
