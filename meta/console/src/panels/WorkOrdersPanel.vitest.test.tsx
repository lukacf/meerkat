/**
 * The Work orders panel: one list of the orders the gateway shows the
 * caller, and one order in a detail view beside it. It offers no work:
 * agents make work orders.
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
import { act, cleanup, fireEvent, render, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { WORK_ORDER_REFUSED_CODE, type WorkOrderDoor, type WorkOrderWrite } from "../lib/work-orders";
import { createWorkOrderItemTitles, type WorkOrderItemWords } from "../lib/work-order-item-titles";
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
const OPERATOR: WorkOrderDoor = { readOnly: false, operator: true };

interface Script {
  door: WorkOrderDoor;
  /** What each list answers: a page's orders, an error to reject with, an
   * answer as it is, or a function of the cursor the read names. */
  pending: unknown;
  offered: unknown;
  taken: unknown;
  /** The list of every order of the team. */
  every: unknown;
  /** What the next write answers: an outcome, or an error to reject with. */
  next: { answer?: unknown; error?: unknown } | null;
  /** What the read of one work item answers, by item id: a title (an item
   * with no description), the item's words, null (the gateway gave no
   * item), an error to reject with, or a function that answers. Absent:
   * the door has no read of an item. */
  titles?: Record<string, unknown>;
  reads: WorkOrdersAsked[];
  /** The cursor each read named, beside `reads`. */
  cursors: (string | undefined)[];
  writes: { write: WorkOrderWrite; params: Wire }[];
  /** The items whose title was asked for, in the order asked. */
  titleReads: string[];
}

function script(over: Partial<Script> = {}): Script {
  return { door: ALL, pending: [], offered: [], taken: [], every: [], next: null, reads: [], cursors: [], writes: [], titleReads: [], ...over };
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
      const list = asked.list === "pending" ? of.pending : asked.list === "all" ? of.every : asked.side === "offerer" ? of.offered : of.taken;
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
    ...(of.titles ? {
      readItem: async (itemId: string) => {
        of.titleReads.push(itemId);
        const answer = of.titles?.[itemId];
        const words = (value: unknown): WorkOrderItemWords | null => {
          if (typeof value === "string") return { title: value, description: null };
          return (value ?? null) as WorkOrderItemWords | null;
        };
        if (typeof answer === "function") return words(await (answer as () => Promise<unknown>)());
        if (answer && typeof answer === "object" && "reject" in answer) throw (answer as { reject: unknown }).reject;
        return words(answer);
      },
    } : {}),
  };
}

type View = ReturnType<typeof render>;

/** The lists are read, and no read is under way. */
async function quiet(view: View) {
  await waitFor(() => {
    expect(view.queryByTestId("work-orders-loading")).toBeNull();
    expect(view.getByTestId("work-orders").getAttribute("aria-busy")).toBe("false");
  });
}

let keys = 0;

/** The panel over a script, as every row renders it; `props` replace what a row gives of its own. */
const panelOf = (of: Script, props: Partial<React.ComponentProps<typeof WorkOrdersPanel>> = {}) => (
  <WorkOrdersPanel
    api={apiOf(of)}
    memberTitle={(id) => ({ "mob/team/agent/scout": "Scout, the reviewer", "ana@example.com": "Ana Lima" } as Record<string, string>)[id]}
    itemTitle={(id) => (id === "item-7" ? "Ship the fix" : undefined)}
    // Each row keeps the titles it read to itself.
    readTitles={createWorkOrderItemTitles()}
    newKey={() => `key-${(keys += 1)}`}
    actKeys={new Map()}
    now={() => Date.parse("2031-01-01T09:00:00Z")}
    {...props}
  />
);

async function shown(of: Script, props: Partial<React.ComponentProps<typeof WorkOrdersPanel>> = {}) {
  keys = 0;
  const view = render(panelOf(of, props));
  await quiet(view);
  return view;
}

/** How many lists the door of a script is asked: every order too, where it says the caller is an operator. */
const listsOf = (of: Script) => ((of.door as WorkOrderDoor | null | undefined)?.operator === true ? 4 : 3);

const rowOf = (view: View, at: string) => view.getByTestId(`work-order:${at}`);
const rowsOf = (view: View) => [...view.container.querySelectorAll("[data-testid^='work-order:']")].map((row) => row.getAttribute("data-testid"));
const partiesOf = (row: HTMLElement) => within(row).getByTestId("work-order-parties").textContent;
const titleOf = (row: HTMLElement) => row.querySelector(".work-orders__title")?.textContent;
const idOf = (at: string) => at.slice(at.indexOf(":") + 1);

/** The detail of the order listed at `at`: its row is pressed where the detail is not open yet. */
async function detailOf(view: View, at: string) {
  const testId = `work-order-detail:${idOf(at)}`;
  if (!view.queryByTestId(testId)) fireEvent.click(await view.findByTestId(`work-order:${at}`));
  return view.findByTestId(testId);
}
const actionsOf = (detail: HTMLElement) => [...detail.querySelectorAll("[data-testid^='work-order-action:']")].map((button) => button.textContent);
const sectionLines = (detail: HTMLElement, section: string) => [...within(detail).getByTestId(section).querySelectorAll("p")].map((line) => line.textContent);
const valueOf = (detail: HTMLElement, testId: string) => within(detail).getByTestId(testId).querySelector("dd")?.textContent;
const saidAt = async (view: View, at: string) => (await view.findByTestId(`work-order-said-text:${at}`)).textContent;
const keysOf = (of: Script) => of.writes.map((sent) => sent.params.operation_key);

/** Wait until the lists were read again after the last write: once at the start, once after each write. */
async function settled(view: View, of: Script) {
  await waitFor(() => expect(of.reads).toHaveLength(listsOf(of) * (1 + of.writes.length)));
  await quiet(view);
}

/** Press a control of an order's detail once the lists are settled, and wait for the write it sends. */
async function press(view: View, of: Script, testId: string, at = "acceptor:order-1") {
  await settled(view, of);
  await detailOf(view, at);
  const sent = of.writes.length;
  fireEvent.click(await view.findByTestId(testId));
  await waitFor(() => expect(of.writes).toHaveLength(sent + 1));
}

const ACCEPT = "work-order-action:acceptor:order-1:accept";
const SEATED = { kind: "local", key: { kind: "agent", id: "mob/team/agent/scout" }, seat: { mob_incarnation: "inc-1", member_generation: 2 } };
const RANGER = { kind: "local", key: { kind: "agent", id: "mob/team/agent/ranger" } };
const UNREAD = "The gateway's answer could not be read, so the console cannot say whether this was done. The work orders are being read again.";
const MISMATCH = "The gateway's answer is not the receipt of what was sent, so the console cannot say whether this was done. The work orders are being read again.";
const GATEWAY_ERROR = "The gateway answered an error. The console cannot say whether anything was changed. The work orders are being read again.";
const UNKNOWN_CODE = "The request was refused with an answer this console has no words for. It cannot say whether anything was changed. The work orders are being read again.";
const LEDGER_ERROR = "The host's work ledger answered an error. The console cannot say whether anything was changed. The work orders are being read again.";
const READ_ONLY_WORDS = "This console is read-only. Work orders are shown as they are, and nothing can be changed here.";
/** An order between two members: one the caller is no party of. */
const foreign = (members: Wire = {}) => wireOrder({ id: "order-77", version: 6, state: "accepted", terms: {}, offerer: RANGER, acceptor: SEATED, ...members });

afterEach(() => cleanup());

describe("mock: the one list of the Work orders panel", () => {
  it("mock: asks for the caller's own sides, takes which side it is on from the question, and lists each order once", async () => {
    const of = script({ pending: [wireOrder()], offered: [wireOrder({ id: "order-2" })], taken: [wireOrder(), wireOrder({ id: "order-3", state: "accepted" })] });
    const view = await shown(of);
    expect(of.reads).toEqual([{ list: "pending", side: "acceptor" }, { list: "mine", side: "offerer" }, { list: "mine", side: "acceptor" }]);
    // The first page of each list: no cursor is named.
    expect(of.cursors).toEqual([undefined, undefined, undefined]);
    // One list: the offer that waits for the caller is shown once, though two answers carry it, and it leads.
    // Orders offered at the same time keep the order of the answers: what was offered to the caller, then what it offered.
    expect(rowsOf(view)).toEqual(["work-order:acceptor:order-1", "work-order:acceptor:order-3", "work-order:offerer:order-2"]);
    expect(view.container.querySelectorAll("[data-testid='work-orders-rows']")).toHaveLength(1);
    // The same order is the acceptor's where it was asked as one, and the offerer's where it was asked as the other.
    expect(partiesOf(rowOf(view, "acceptor:order-1"))).toBe("Offered by Ana Lima to you");
    expect(partiesOf(rowOf(view, "offerer:order-2"))).toBe("Offered by you to Scout, the reviewer");
    expect(partiesOf(rowOf(view, "acceptor:order-3"))).toBe("Offered by Ana Lima, taken by you");
    // The panel has one heading, its own; no list has another.
    expect([...view.container.querySelectorAll("h1, h2, h3, h4")].map((heading) => heading.textContent)).toEqual(["Work orders"]);
    // A door that does not say the caller is an operator is not asked for every order, and offers no filter for the caller's own.
    expect(view.queryByTestId("work-orders-filter:mine")).toBeNull();
  });

  it("mock: shows a row by the work's title, who offered it and who took it, how it stands and when it changed", async () => {
    const view = await shown(script({
      pending: [wireOrder()],
      taken: [wireOrder({ id: "order-3", state: "closed", closure: { outcome: "completed", evidence: [{ kind: "item", evidence_id: "e1" }] }, terminal_at: "2030-12-31T12:00:00Z" })],
    }));
    const waiting = rowOf(view, "acceptor:order-1");
    expect(waiting.getAttribute("data-mark")).toBe("offered");
    expect(titleOf(waiting)).toBe("Review the release notes");
    // An offer that waits for the caller says so in the row, in place of its state.
    expect(within(waiting).getByTestId("work-order-needs-answer").textContent).toBe("Needs your answer");
    expect(within(waiting).queryByTestId("work-order-state")).toBeNull();
    const closed = rowOf(view, "acceptor:order-3");
    expect([closed.getAttribute("data-mark"), within(closed).getByTestId("work-order-state").textContent]).toEqual(["closed", "Closed"]);
    expect(closed.querySelector("time")?.getAttribute("datetime")).toBe("2030-12-31T12:00:00.000Z");
    // The header says the list in figures.
    expect(view.getByTestId("work-orders-total").textContent).toBe("2 work orders");
    expect(view.getByTestId("work-orders-waiting-for-you").textContent).toBe("1 waits for your answer");
    // A row is one control: it holds no action of its own.
    expect(view.getByTestId("work-orders-rows").querySelectorAll("[data-testid^='work-order-action:']")).toHaveLength(0);
  });

  it("mock: names a party by its title, by its own name where the roster has none, a person by the name it signs in with, and never by an owner key", async () => {
    const view = await shown(script({
      door: OPERATOR,
      every: [
        wireOrder({ id: "order-2", offerer: { kind: "local", key: { kind: "principal", id: "zed@example.com" } }, acceptor: { kind: "local", key: { kind: "agent", id: "mob/team/agent/ghost" } } }),
        wireOrder({ id: "order-3", offerer: { kind: "local", key: { kind: "principal", id: "host" } }, acceptor: { kind: "counterpart", exchange: "reviews", generation: 2, party_ref: "x" } }),
        wireOrder({ id: "order-4", offerer: { kind: "guild" }, acceptor: { kind: "local", key: { kind: "session", id: "0198-aa" } } }),
      ],
    }));
    expect(partiesOf(rowOf(view, "operator:order-2"))).toBe("Offered by zed@example.com to Ghost");
    expect(partiesOf(rowOf(view, "operator:order-3"))).toBe("Offered by The host to Another team");
    expect(partiesOf(rowOf(view, "operator:order-4"))).toBe("Offered by Not known to Another party");
    expect(view.getByTestId("work-orders-rows").textContent).not.toMatch(/mob\/team\/agent|0198-aa/);
    // The keys are technical details of the detail view, and of nothing else.
    const detail = await detailOf(view, "operator:order-2");
    expect(valueOf(detail, "work-order-detail-acceptor")).toBe("Ghost");
    expect([...detail.querySelectorAll(".cc-tech")].some((technical) => technical.textContent?.includes("mob/team/agent/ghost"))).toBe(true);
    for (const section of ["work-order-detail-who", "work-order-detail-standing"]) expect(within(detail).getByTestId(section).textContent).not.toContain("mob/team/agent");
  });

  it("pages a colony of offers and matches titles, parties and order IDs beyond the current page", async () => {
    const of = script({
      pending: Array.from({ length: 520 }, (_, i) => wireOrder({
        id: "request-" + (i + 1),
        subject: { proposed: { title: "Manifest " + (i + 1), description: "Private instructions" } },
      })),
    });
    const view = await shown(of);
    const search = (value: string) => fireEvent.change(view.getByTestId("work-orders-search"), { target: { value } });
    expect(rowsOf(view)).toHaveLength(24);
    fireEvent.change(view.getByLabelText("Select range of work orders"), { target: { value: "21" } });
    expect(rowsOf(view)).toHaveLength(16);
    expect(titleOf(rowOf(view, "acceptor:request-520"))).toBe("Manifest 520");
    search("manifest 219 lima");
    expect(rowsOf(view)).toEqual(["work-order:acceptor:request-219"]);
    search("request-305");
    expect(rowsOf(view)).toEqual(["work-order:acceptor:request-305"]);
    search("private instructions");
    expect(rowsOf(view)).toEqual([]);
    fireEvent.keyDown(view.getByTestId("work-orders-search"), { key: "Escape" });
    expect(rowsOf(view)[0]).toBe("work-order:acceptor:request-1");
    expect(of.reads).toHaveLength(3);
  });

  it("keeps a query over a server cursor and finds a title arriving on a later page", async () => {
    let finish!: (title: WorkOrderItemWords) => void;
    const pending = new Promise<WorkOrderItemWords>(resolve => { finish = resolve; });
    const of = script({
      taken: (cursor?: string) => cursor
        ? { orders: [wireOrder({ id: "later", subject: { item: { item_id: "item-9", item_revision: 3 } } })], next_cursor: null }
        : { orders: [wireOrder()], next_cursor: "next" },
      titles: { "item-9": () => pending },
    });
    const view = await shown(of);
    fireEvent.change(view.getByTestId("work-orders-search"), { target: { value: "overnight" } });
    expect(view.getByTestId("work-orders-none").textContent).toContain("No matches in loaded orders");
    fireEvent.click(view.getByTestId("work-orders-more"));
    await waitFor(() => expect(of.titleReads).toEqual(["item-9"]));
    expect(rowsOf(view)).toEqual([]);
    await act(async () => { finish({ title: "Overnight shipment", description: null }); });
    await waitFor(() => expect(rowsOf(view)).toEqual(["work-order:acceptor:later"]));
    expect(of.reads).toHaveLength(4);
    expect(of.cursors[3]).toBe("next");
  });

  it("mock: filters the list by how an order stands, counts each group, and says a filter that shows nothing", async () => {
    const of = script({
      pending: [wireOrder()],
      offered: [wireOrder({ id: "order-2", state: "accepted" }), wireOrder({ id: "order-4", state: "withdrawn" }), wireOrder({ id: "order-5", standing: "holder_asleep" })],
      taken: [wireOrder({ id: "order-3", state: "declined" })],
    });
    const view = await shown(of);
    const count = (group: string) => view.getByTestId(`work-orders-filter:${group}`).querySelector(".cc-count")?.textContent;
    expect([count("waiting"), count("held"), count("ended")]).toEqual(["1", "1", "2"]);
    expect(view.getByTestId("work-orders-filter:ended").textContent).toContain("Ended");
    // An order whose standing this console does not know is in no group: it is listed while no group is chosen.
    expect(rowsOf(view)).toHaveLength(5);
    fireEvent.click(view.getByTestId("work-orders-filter:ended"));
    expect(view.getByTestId("work-orders-filter:ended").getAttribute("aria-pressed")).toBe("true");
    expect(rowsOf(view)).toEqual(["work-order:acceptor:order-3", "work-order:offerer:order-4"]);
    // Two groups together show the orders of either.
    fireEvent.click(view.getByTestId("work-orders-filter:waiting"));
    expect(rowsOf(view)).toEqual(["work-order:acceptor:order-1", "work-order:acceptor:order-3", "work-order:offerer:order-4"]);
    fireEvent.click(within(view.getByTestId("work-orders-filters")).getByText("Clear"));
    expect(rowsOf(view)).toHaveLength(5);
    // A group that holds nothing says so, and offers the way back.
    cleanup();
    const none = await shown(script({ pending: [wireOrder()] }));
    fireEvent.click(none.getByTestId("work-orders-filter:held"));
    expect(rowsOf(none)).toEqual([]);
    expect(none.getByTestId("work-orders-none").textContent).toContain("No work is held under a work order now.");
    fireEvent.click(none.getByTestId("work-orders-filter-clear"));
    expect(rowsOf(none)).toEqual(["work-order:acceptor:order-1"]);
  });

  it("mock: says a list that could not be read beside what was read, entries that are no order, and an answer that lists an order twice", async () => {
    const of = script({
      pending: { reject: refused("actor_required", "no actor is bound") },
      offered: { orders: "none" },
      taken: { orders: [wireOrder({ id: "order-9", state: "accepted" }), { id: "broken" }, wireOrder({ id: "order-9", state: "accepted", version: 7 })], next_cursor: null },
    });
    const view = await shown(of);
    // What was read is listed; the rest is said, with the read's own sentence and no word of any change.
    expect(rowsOf(view)).toEqual(["work-order:acceptor:order-9"]);
    expect(view.getByTestId("work-orders-partial-text").textContent)
      .toBe("Some work orders could not be read, so this list may be incomplete. The host does not know who you are for work orders. Sign in, then read them again.");
    expect(view.getByTestId("work-orders-unreadable").textContent).toBe("1 work order of the answer could not be read and is not shown.");
    expect(view.getByTestId("work-orders-repeated").textContent).toBe("1 entry of the answer names a work order that is already listed; it is shown once.");
    // Reading again asks every list again.
    of.pending = [];
    of.offered = [];
    fireEvent.click(view.getByTestId("work-orders-retry"));
    await waitFor(() => expect(of.reads).toHaveLength(6));
    await quiet(view);
    expect(view.queryByTestId("work-orders-partial")).toBeNull();
  });

  it("mock: says in the panel's place that no list could be read, with the read's sentence and a way to read again", async () => {
    const denied = { reject: gatewayError(-32030, "access_denied", "access denied: workgraph.view") };
    const of = script({ pending: denied, offered: denied, taken: denied });
    const view = await shown(of);
    const error = view.getByTestId("work-orders-error");
    expect(error.textContent).toContain("Couldn't load work orders");
    expect(view.getByTestId("work-orders-refused-text").textContent).toBe("The host's access settings do not let you see these work orders.");
    expect(error.textContent).not.toMatch(/[Nn]othing was changed/);
    expect([...error.querySelectorAll(".cc-tech")].some((technical) => technical.textContent?.includes("access denied: workgraph.view"))).toBe(true);
    expect(view.queryByTestId("work-orders-filters")).toBeNull();
    // No answer at all, and an answer that is no list, are not read as an empty list.
    cleanup();
    const lost = { reject: new Error("timed out") };
    const odd = script({ pending: lost, offered: { orders: "none" }, taken: lost });
    const unread = await shown(odd);
    expect(unread.getByTestId("work-orders-refused-text").textContent).toBe("These work orders could not be read.");
    expect(unread.queryByTestId("work-orders-empty")).toBeNull();
    odd.pending = [wireOrder()];
    odd.offered = [];
    odd.taken = [];
    fireEvent.click(unread.getByTestId("work-orders-retry"));
    expect(await unread.findByTestId("work-order:acceptor:order-1")).toBeTruthy();
  });

  it("mock: says the read's own sentence where the lists say there is no work ledger, and offers nothing there", async () => {
    const noLedger = { reject: gatewayError(-32041, "workgraph_unavailable", "workgraph is not configured on this runtime") };
    const of = script({ door: OPERATOR, pending: noLedger, offered: noLedger, taken: noLedger, every: noLedger });
    const view = await shown(of);
    expect(view.getByTestId("work-orders-unavailable").textContent).toContain("This team keeps no work orders");
    expect(view.getByTestId("work-orders-refused-text").textContent).toBe("This host has no shared work ledger set up, so it keeps no work orders.");
    expect(view.container.querySelectorAll("[data-testid^='work-order-action:'], [data-testid='work-orders-retry']")).toHaveLength(0);
    expect(of.writes).toEqual([]);
  });

  it("mock: says an empty list in the words of who reads it", async () => {
    const person = await shown(script());
    expect(person.getByTestId("work-orders-empty").textContent).toContain("No work orders yet");
    expect(person.getByTestId("work-orders-empty").textContent)
      .toContain("Agents offer work to each other, and to people, with work orders. None involves you: an offer made to you is listed here for your answer.");
    expect(person.getByTestId("work-orders-total").textContent).toBe("0 work orders");
    expect(person.queryByTestId("work-orders-filters")).toBeNull();
    cleanup();
    const operator = await shown(script({ door: OPERATOR }));
    expect(operator.getByTestId("work-orders-empty").textContent)
      .toContain("Agents offer work to each other, and to people, with work orders. None has been made in this team.");
  });

  it("mock: shows the loading state in the list's place until its first lists are answered, and no row, empty list or error there", async () => {
    let answer: () => void = () => {};
    const asked = new Promise<void>((resolve) => {
      answer = resolve;
    });
    // Each list answers only once the row lets it.
    const held = (orders: Wire[]) => () => asked.then(() => ({ orders, next_cursor: null }));
    const of = script({ pending: held([wireOrder()]), offered: held([]), taken: held([wireOrder()]) });
    keys = 0;
    const view = render(panelOf(of));
    const loading = await view.findByTestId("work-orders-loading");
    await waitFor(() => expect(of.reads).toHaveLength(listsOf(of)));
    // The kit's loading state, named for a reader that does not see it.
    expect(loading.classList.contains("cc-skeleton")).toBe(true);
    expect(loading.getAttribute("role")).toBe("status");
    expect(loading.textContent).toBe("Loading work orders");
    expect(view.getByTestId("work-orders").getAttribute("aria-busy")).toBe("true");
    // Nothing is said of the orders before a list has answered: no row, no count, no filter, and none of the other states.
    expect(view.getByTestId("work-orders-summary").textContent).toBe("Loading work orders");
    expect(rowsOf(view)).toEqual([]);
    for (const other of ["work-orders-rows", "work-orders-total", "work-orders-filters", "work-orders-empty", "work-orders-error", "work-orders-unavailable", "work-orders-none"]) {
      expect(view.queryByTestId(other), other).toBeNull();
    }
    // The lists answer: the loading state goes, and the list is shown in its place.
    await act(async () => answer());
    await quiet(view);
    expect(rowsOf(view)).toEqual(["work-order:acceptor:order-1"]);
    expect(view.getByTestId("work-orders-total").textContent).toBe("1 work order");
    expect(view.queryByTestId("work-orders-empty")).toBeNull();
  });

  it("mock: has no form to offer work, whatever the door takes", async () => {
    for (const door of [ALL, OPERATOR]) {
      const view = await shown(script({ door, pending: [wireOrder()], offered: [wireOrder({ id: "order-2" })] }));
      await detailOf(view, "acceptor:order-1");
      expect(view.container.querySelector("form")).toBeNull();
      expect(view.container.querySelectorAll("[data-testid^='work-order-offer'], [data-testid='work-orders:offer']")).toHaveLength(0);
      expect(view.container.textContent).not.toMatch(/Offer work/);
      cleanup();
    }
  });
});

describe("mock: every order of a team, for an operator", () => {
  it("mock: asks for every order only where the door says the caller is an operator, and lists the caller's own among them by their side", async () => {
    const of = script({
      door: OPERATOR,
      pending: [wireOrder()],
      taken: [wireOrder()],
      every: [foreign(), wireOrder(), foreign({ id: "order-78", state: "offered" })],
    });
    const view = await shown(of);
    expect(of.reads).toEqual([{ list: "pending", side: "acceptor" }, { list: "mine", side: "offerer" }, { list: "mine", side: "acceptor" }, { list: "all" }]);
    // The caller's own order is its own; an order between two members is one it is no party of, and reads without a "you".
    expect(rowsOf(view)).toEqual(["work-order:acceptor:order-1", "work-order:operator:order-77", "work-order:operator:order-78"]);
    expect(partiesOf(rowOf(view, "operator:order-77"))).toBe("Offered by Ranger, taken by Scout, the reviewer");
    expect(partiesOf(rowOf(view, "operator:order-78"))).toBe("Offered by Ranger to Scout, the reviewer");
    // An offer between two members waits for neither the caller's answer nor its attention.
    expect(within(rowOf(view, "operator:order-78")).queryByTestId("work-order-needs-answer")).toBeNull();
    expect(within(rowOf(view, "operator:order-78")).getByTestId("work-order-state").textContent).toBe("Offered");
    expect(view.getByTestId("work-orders-waiting-for-you").textContent).toBe("1 waits for your answer");
    // "Mine" shows the caller's own orders only, and counts them.
    const mine = view.getByTestId("work-orders-filter:mine");
    expect(mine.querySelector(".cc-count")?.textContent).toBe("1");
    fireEvent.click(mine);
    expect(rowsOf(view)).toEqual(["work-order:acceptor:order-1"]);
    fireEvent.click(view.getByTestId("work-orders-filter:held"));
    expect(view.getByTestId("work-orders-none").textContent).toContain("No work order matches these filters.");
    // A door that says anything else is not asked.
    cleanup();
    for (const door of [ALL, { readOnly: false, operator: "yes" }, { readOnly: false, operator: 1 }] as unknown as WorkOrderDoor[]) {
      const other = script({ door, every: [foreign()] });
      const quietly = await shown(other);
      expect(other.reads.some((asked) => asked.list === "all"), JSON.stringify(door)).toBe(false);
      expect(rowsOf(quietly)).toEqual([]);
      cleanup();
    }
  });

  it("mock: shows the caller's own orders where the gateway refuses the list of every order to it, and says nothing of that", async () => {
    const of = script({ door: OPERATOR, pending: [wireOrder()], every: { reject: gatewayError(-32030, "access_denied", "access denied: runtime.admin") } });
    const view = await shown(of);
    expect(rowsOf(view)).toEqual(["work-order:acceptor:order-1"]);
    expect(view.queryByTestId("work-orders-partial")).toBeNull();
    expect(view.queryByTestId("work-orders-filter:mine")).toBeNull();
    expect(view.container.textContent).not.toContain("access");
    // Any other failure of that list is said: the list may be incomplete.
    cleanup();
    const broken = await shown(script({ door: OPERATOR, pending: [wireOrder()], every: { reject: gatewayError(-32051, "workgraph_error", "disk") } }));
    expect(broken.getByTestId("work-orders-partial-text").textContent)
      .toBe("Some work orders could not be read, so this list may be incomplete. The host's work ledger answered an error, so these work orders could not be read.");
  });

  it("mock: lets an operator end an accepted order it is no party of, only after the second step, naming the version that was listed", async () => {
    const of = script({ door: OPERATOR, every: [foreign({ standing: "holder_lapsed_unobserved" })], next: { answer: receipt("committed", "lapsed", "order-77") } });
    const view = await shown(of);
    const detail = await detailOf(view, "operator:order-77");
    // An operator is no party: both parties are named, and nothing reads "you".
    expect([valueOf(detail, "work-order-detail-offerer"), valueOf(detail, "work-order-detail-acceptor")]).toEqual(["Ranger", "Scout, the reviewer"]);
    expect(detail.textContent).not.toMatch(/\b[Yy]ou(r)?\b/);
    expect(actionsOf(detail)).toEqual(["End this work order"]);
    // The first press sends nothing; the second step does, with the version the list gave.
    fireEvent.click(view.getByTestId("work-order-action:operator:order-77:sever"));
    expect(of.writes).toEqual([]);
    expect(view.getByTestId("work-order-sever-words:operator:order-77").textContent).toBe("Ending a work order cannot be taken back.");
    of.every = [foreign({ state: "lapsed", version: 7 })];
    await press(view, of, "work-order-sever-send:operator:order-77", "operator:order-77");
    expect(of.writes[0]).toEqual({ write: "sever", params: { order_id: "order-77", expected_version: 6, operation_key: "key-1" } });
    expect(await saidAt(view, "operator:order-77")).toBe("The work order is ended: its holder held the item no longer.");
    // After the answer the lists are read again; the ended order offers nothing, and what was said stays with it.
    await settled(view, of);
    expect(actionsOf(await detailOf(view, "operator:order-77"))).toEqual([]);
    expect(view.queryByTestId("work-orders-said-unlisted")).toBeNull();
  });

  it("mock: asks the host about an order that reads as current, and offers an operator nothing else", async () => {
    const of = script({
      door: OPERATOR,
      every: [foreign(), foreign({ id: "order-78", acceptor: RANGER }), foreign({ id: "order-79", state: "offered" }), foreign({ id: "order-80", state: "closed", closure: { outcome: "failed", evidence: [] } })],
      next: { error: refused("order_state_mismatch", "work order order-77 is accepted") },
    });
    const view = await shown(of);
    const current = await detailOf(view, "operator:order-77");
    expect(actionsOf(current)).toEqual(["End it if the holder is gone"]);
    expect(view.getByTestId("work-order-action-hint:operator:order-77:sever").textContent)
      .toBe("Ask the host to check the holder. It decides from the seat and item as they stand now.");
    fireEvent.click(view.getByTestId("work-order-action:operator:order-77:sever"));
    expect(view.getByTestId("work-order-sever-send:operator:order-77").textContent).toBe("Ask the host to end it");
    await press(view, of, "work-order-sever-send:operator:order-77", "operator:order-77");
    expect(await saidAt(view, "operator:order-77")).toBe("The work order is not in the state this needs, so this was not taken. The work orders are being read again: see how it stands now.");
    await settled(view, of);
    // An accepted order whose read carries no seat for its holder cannot be ended, and says why.
    const unseated = await detailOf(view, "operator:order-78");
    expect(actionsOf(unseated)).toEqual([]);
    expect(view.getByTestId("work-order-no-action:operator:order-78").textContent)
      .toBe("Nothing can be ended for this work order as it reads: only an accepted work order whose holder is gone is ended here.");
    // An operator answers no offer and closes nothing: an order in another state has no action, and no line about one.
    for (const id of ["order-79", "order-80"]) {
      const detail = await detailOf(view, `operator:${id}`);
      expect(actionsOf(detail), id).toEqual([]);
      expect(view.queryByTestId(`work-order-actions:operator:${id}`), id).toBeNull();
    }
  });

  it("mock: offers an operator no end on a console that takes no write", async () => {
    for (const door of [{ readOnly: true, operator: true }, { readOnly: false, writes: false, operator: true }]) {
      const of = script({ door, every: [foreign({ standing: "holder_lapsed_unobserved" })] });
      const view = await shown(of);
      // Every order is still listed and read.
      const detail = await detailOf(view, "operator:order-77");
      expect(valueOf(detail, "work-order-detail-offerer")).toBe("Ranger");
      expect(view.container.querySelectorAll("[data-testid^='work-order-action:']"), JSON.stringify(door)).toHaveLength(0);
      expect(of.writes).toEqual([]);
      cleanup();
    }
  });
});

describe("mock: the detail of a work order", () => {
  it("mock: opens beside the list, and says who, how it stands, the work and the terms with the stated time", async () => {
    const view = await shown(script({ pending: [wireOrder()] }));
    expect(view.container.querySelector("[data-testid^='work-order-detail:']")).toBeNull();
    const detail = await detailOf(view, "acceptor:order-1");
    expect(rowOf(view, "acceptor:order-1").getAttribute("aria-current")).toBe("true");
    expect(within(detail).getByRole("heading").textContent).toBe("Review the release notes");
    expect(within(detail).getByTestId("work-order-detail-state").textContent).toBe("Offered");
    expect(within(detail).getByTestId("work-order-detail-parties").textContent).toBe("Offered by Ana Lima to you");
    expect([valueOf(detail, "work-order-detail-offerer"), valueOf(detail, "work-order-detail-acceptor")]).toEqual(["Ana Lima", "Scout, the reviewer"]);
    expect(within(detail).getByTestId("work-order-detail-acceptor").querySelector("dt")?.textContent).toBe("Offered to");
    expect(sectionLines(detail, "work-order-detail-standing")).toEqual([
      "You are asked to take on this work: accepting creates the item, with you as its holder.",
      "It waits for your answer.",
    ]);
    expect(sectionLines(detail, "work-order-detail-work")).toEqual(["Before Friday."]);
    const terms = sectionLines(detail, "work-order-detail-terms");
    expect(terms).toHaveLength(2);
    expect(terms[0]).toMatch(/^The offer stands until .+\.$/);
    expect(terms[1]).toBe("Note from the offerer: Thank you.");
    expect(actionsOf(detail)).toEqual(["Accept", "Decline"]);
    // The detail closes by its own control, and by its row.
    fireEvent.click(within(detail).getByTestId("work-order-detail-close"));
    expect(view.queryByTestId("work-order-detail:order-1")).toBeNull();
    await detailOf(view, "acceptor:order-1");
    fireEvent.click(rowOf(view, "acceptor:order-1"));
    expect(view.queryByTestId("work-order-detail:order-1")).toBeNull();
  });

  it("mock: shows the history of an order in words, with who made each step, and the holder's result as its own text", async () => {
    const result = "<b>Three checks complete.</b>";
    const step = (input: string, party: unknown, at: string, more: Wire = {}) => ({ step: "decision", input, actor: { party, source: "tool" }, at, ...more });
    const done = wireOrder({
      state: "closed",
      version: 5,
      acceptor: SEATED,
      closure: { outcome: "completed", evidence: [{ kind: "item", evidence_id: "e1" }], result },
      decisions: [
        step("offer", { kind: "local", key: { kind: "principal", id: "ana@example.com" } }, "2030-12-31T10:00:00Z"),
        step("accept", SEATED, "2030-12-31T10:05:00Z"),
        step("close", SEATED, "2030-12-31T12:00:00Z"),
        { step: "decision", input: "audit", at: "2030-12-31T12:01:00Z" },
        { input: "", at: "2030-12-31T12:02:00Z" },
      ],
    });
    const declined = wireOrder({
      id: "order-2",
      state: "declined",
      decisions: [step("decline", SEATED, "2030-12-31T11:00:00Z", { reason: { code: "offer_expired", note: "Too late for this one." } })],
    });
    const view = await shown(script({ offered: [done, declined] }));
    const detail = await detailOf(view, "offerer:order-1");
    expect(within(detail).getByTestId("work-order-detail-acceptor").querySelector("dt")?.textContent).toBe("Taken by");
    expect([...detail.querySelectorAll("[data-testid='work-order-step'] .work-orders__step")].map((line) => line.textContent)).toEqual([
      "Ana Lima offered the work",
      "Scout, the reviewer accepted it",
      "Scout, the reviewer closed it as completed",
      "A step this console has no words for",
    ]);
    expect(detail.querySelectorAll("[data-testid='work-order-step'] time")).toHaveLength(4);
    // The result is the holder's own text: shown as text, once, and said to be a report.
    const shownResult = within(detail).getByTestId("work-order-detail-result");
    expect(shownResult.querySelector("blockquote")?.textContent).toBe(result);
    expect(shownResult.querySelector("b")).toBeNull();
    expect(shownResult.textContent).toContain("It is their report, not a check of it.");
    expect(sectionLines(detail, "work-order-detail-standing")).toEqual([
      "You asked for this work.",
      "Closed as completed.",
      "The closure names 1 piece of evidence.",
    ]);
    // A stated reason: its typed cause in words, and its note as the words of whoever stated it.
    const other = await detailOf(view, "offerer:order-2");
    const stated = other.querySelector("[data-testid='work-order-step']")!;
    expect(stated.querySelector(".work-orders__step")?.textContent).toBe("Scout, the reviewer declined it");
    expect(stated.querySelector(".work-orders__note")?.textContent).toBe("Reason given: the offer's time ran out.");
    expect(stated.querySelector("blockquote")?.textContent).toBe("Too late for this one.");
  });

  it("mock: renders nothing the read does not carry", async () => {
    const bare = wireOrder({ terms: undefined, subject: { proposed: { title: "Tidy the backlog" } }, offerer: { kind: "guild" } });
    const view = await shown(script({ pending: [bare] }));
    const detail = await detailOf(view, "acceptor:order-1");
    expect(sectionLines(detail, "work-order-detail-standing")).toEqual([
      "You are asked to take on this work: accepting creates the item, with you as its holder.",
      "It waits for your answer.",
    ]);
    for (const section of ["work-order-detail-work", "work-order-detail-terms", "work-order-detail-history", "work-order-detail-result"]) expect(within(detail).queryByTestId(section), section).toBeNull();
    expect(detail.textContent).not.toMatch(/stands until|Note from|lasts/);
    // A party in a shape the console does not know is said so, with no id made up for it.
    expect(valueOf(detail, "work-order-detail-offerer")).toBe("Not known");
    expect([...detail.querySelectorAll(".cc-tech")].some((technical) => technical.textContent?.includes("Offerer"))).toBe(false);
    // A party the console cannot read: the order cannot be accepted here.
    expect(view.getByTestId("work-order-withheld:acceptor:order-1").textContent)
      .toBe("This console cannot read what this work order asks or who its parties are, so it cannot be accepted here. It can be declined.");
  });

  it("mock: shows a run-out offer, an out-of-date acceptance and a standing it does not know, each with no action", async () => {
    const of = script({
      pending: [wireOrder({ standing: "offer_expired_unobserved" }), wireOrder({ id: "order-2", standing: "holder_asleep" })],
      taken: [wireOrder({ id: "order-3", state: "accepted", standing: "holder_lapsed_unobserved" })],
    });
    const view = await shown(of);
    const ranOut = rowOf(view, "acceptor:order-1");
    expect([ranOut.getAttribute("data-mark"), within(ranOut).getByTestId("work-order-state").textContent]).toEqual(["run_out", "Run out"]);
    expect(within(rowOf(view, "acceptor:order-2")).getByTestId("work-order-state").textContent).toBe("Not known");
    expect(within(rowOf(view, "acceptor:order-3")).getByTestId("work-order-state").textContent).toBe("Accepted, out of date");
    // None of them waits for the caller's answer.
    expect(view.queryByTestId("work-orders-waiting-for-you")).toBeNull();
    const detail = await detailOf(view, "acceptor:order-1");
    expect(within(detail).getByTestId("work-order-detail-standing").textContent)
      .toMatch(/The offer's time ran out at .+\. It can no longer be accepted; no input has recorded that on the order yet\./);
    for (const id of ["order-1", "order-2", "order-3"]) expect(actionsOf(await detailOf(view, `acceptor:${id}`)), id).toEqual([]);
    expect(view.container.querySelector("[data-testid^='work-order-no-action:']")).toBeNull();
  });

  it("mock: says the delivery answer of an offer to another team", async () => {
    const other = { kind: "counterpart", exchange: "reviews" };
    const view = await shown(script({ offered: [wireOrder({ id: "waiting", acceptor: other, carried: "not_yet" })] }));
    const detail = await detailOf(view, "offerer:waiting");
    expect(within(detail).getByTestId("work-order-detail-standing").textContent).toContain("The other team has not received the offer yet.");
    expect(valueOf(detail, "work-order-detail-acceptor")).toBe("Another team");
  });
});

describe("mock: the pages of the list", () => {
  /** The acceptor's list in two pages: the second repeats an order of the first. */
  const twoPages = (second: (cursor?: string) => unknown) => (cursor?: string) =>
    cursor === undefined ? { orders: [wireOrder({ id: "order-5", state: "accepted" }), { id: "broken" }], next_cursor: "c-2" } : second(cursor);

  it("mock: shows more by asking each list that has more from its answer's cursor, and adds the page to what is shown", async () => {
    const of = script({
      taken: twoPages(() => ({ orders: [wireOrder({ id: "order-6", state: "accepted" }), wireOrder({ id: "order-5", state: "closed" })], next_cursor: null })),
    });
    const view = await shown(of);
    expect(rowsOf(view)).toEqual(["work-order:acceptor:order-5"]);
    expect(view.queryByTestId("work-orders-repeated")).toBeNull();
    expect(view.getByTestId("work-orders-more-row").textContent).toContain("There are more than are shown here.");
    fireEvent.click(view.getByTestId("work-orders-more"));
    await waitFor(() => expect(of.reads).toHaveLength(4));
    // The same question, from where the answer said the next page starts; a list that has no more is not asked.
    expect(of.reads[3]).toEqual({ list: "mine", side: "acceptor" });
    expect(of.cursors[3]).toBe("c-2");
    await waitFor(() => expect(view.queryByTestId("work-order:acceptor:order-6")).toBeTruthy());
    // The earlier order stays as it was shown; the entry that names it again is counted, not shown.
    expect(rowsOf(view)).toEqual(["work-order:acceptor:order-5", "work-order:acceptor:order-6"]);
    expect(rowOf(view, "acceptor:order-5").getAttribute("data-mark")).toBe("accepted");
    expect(view.getByTestId("work-orders-repeated").textContent).toBe("1 entry of the answer names a work order that is already listed; it is shown once.");
    // What the first page could not read is still said.
    expect(view.getByTestId("work-orders-unreadable").textContent).toBe("1 work order of the answer could not be read and is not shown.");
    // The last page names no cursor: there is no more to show.
    expect(view.queryByTestId("work-orders-more")).toBeNull();
    expect(view.queryByTestId("work-orders-more-row")).toBeNull();
  });

  it("mock: says a next page that could not be read, and keeps what is shown", async () => {
    for (const second of [() => { throw new Error("timed out"); }, () => ({ orders: "none" }), () => { throw refused("actor_required"); }]) {
      const of = script({ taken: twoPages(second) });
      const view = await shown(of);
      fireEvent.click(view.getByTestId("work-orders-more"));
      expect((await view.findByTestId("work-orders-more-unread")).textContent).toBe("The next work orders could not be read.");
      expect(rowsOf(view)).toEqual(["work-order:acceptor:order-5"]);
      expect(view.getByTestId("work-orders-unreadable").textContent).toBe("1 work order of the answer could not be read and is not shown.");
      // The way to the next page stays: it starts at the same cursor.
      fireEvent.click(view.getByTestId("work-orders-more"));
      await waitFor(() => expect(of.reads).toHaveLength(5));
      expect(of.cursors.slice(3)).toEqual(["c-2", "c-2"]);
      cleanup();
    }
  });

  /** An order of two members about a work item, as the list of every order carries it. */
  const others = () => foreign({ subject: { item: { item_id: "item-9", item_revision: 2 } } });
  const ITEM_WORDS = { "item-9": { title: "Ship the fix", description: "Before the freeze." } };

  it("mock: drops what the list of every order held when its next page is refused for access, as a first read that is refused so holds nothing: the orders of others, the open detail of one and what was read of its item go, and the caller's own orders stay", async () => {
    const DENIED = gatewayError(-32030, "access_denied", "access denied: runtime.admin");
    const of = script({
      door: OPERATOR,
      pending: [wireOrder()],
      // The first page is served to an operator. By the next page the caller is one no more: the gateway judges every request.
      every: (cursor?: string) => {
        if (cursor === undefined) return { orders: [others()], next_cursor: "c-2" };
        throw DENIED;
      },
      titles: ITEM_WORDS,
    });
    const view = await shown(of);
    expect(rowsOf(view).sort()).toEqual(["work-order:acceptor:order-1", "work-order:operator:order-77"]);
    await waitFor(() => expect(titleOf(rowOf(view, "operator:order-77"))).toBe("Ship the fix"));
    expect(of.titleReads).toEqual(["item-9"]);
    const detail = await detailOf(view, "operator:order-77");
    expect(sectionLines(detail, "work-order-detail-work")).toEqual(["Before the freeze."]);

    fireEvent.click(view.getByTestId("work-orders-more"));
    await waitFor(() => expect(of.cursors.filter((cursor) => cursor !== undefined)).toEqual(["c-2"]));
    // The orders of others go with their list, and the detail of one with them; the caller's own order stays.
    await waitFor(() => expect(rowsOf(view)).toEqual(["work-order:acceptor:order-1"]));
    expect(view.queryByTestId("work-order-detail:order-77")).toBeNull();
    // As where a first read is refused so: no way to a next page, no "Mine" filter, and nothing is said of access.
    expect(view.queryByTestId("work-orders-more")).toBeNull();
    expect(view.queryByTestId("work-orders-more-unread")).toBeNull();
    expect(view.queryByTestId("work-orders-filter:mine")).toBeNull();
    expect(view.queryByTestId("work-orders-partial")).toBeNull();
    expect(view.container.textContent).not.toContain("access");
    expect(view.container.textContent).not.toContain("Ship the fix");
    expect(view.container.textContent).not.toContain("Before the freeze.");

    // What was read of that order's item went with it: when the gateway serves the list again, the item is read
    // again, and the detail that was closed does not open by itself.
    of.every = [others()];
    fireEvent.click(view.getByTestId("work-orders-reread"));
    await waitFor(() => expect(view.queryByTestId("work-order:operator:order-77")).toBeTruthy());
    await waitFor(() => expect(of.titleReads).toEqual(["item-9", "item-9"]));
    await waitFor(() => expect(titleOf(rowOf(view, "operator:order-77"))).toBe("Ship the fix"));
    expect(view.queryByTestId("work-order-detail:order-77")).toBeNull();
  });

  it("mock: drops what it held of the list of every order when a later read of that list is refused for access: the detail of an order of others is closed for good, and what was read of its item is forgotten, once", async () => {
    const of = script({ door: OPERATOR, pending: [wireOrder()], every: [others()], titles: ITEM_WORDS });
    const view = await shown(of);
    await waitFor(() => expect(titleOf(rowOf(view, "operator:order-77"))).toBe("Ship the fix"));
    await detailOf(view, "operator:order-77");
    // The caller is an operator no more: the next read of that list is refused.
    of.every = { reject: gatewayError(-32030, "access_denied", "access denied: runtime.admin") };
    fireEvent.click(view.getByTestId("work-orders-reread"));
    await waitFor(() => expect(rowsOf(view)).toEqual(["work-order:acceptor:order-1"]));
    expect(view.queryByTestId("work-order-detail:order-77")).toBeNull();
    expect(view.container.textContent).not.toContain("access");
    // A second refused read finds nothing more to drop, and reads no item: the caller's own order is about none.
    fireEvent.click(view.getByTestId("work-orders-reread"));
    await waitFor(() => expect(of.reads).toHaveLength(12));
    await quiet(view);
    expect(of.titleReads).toEqual(["item-9"]);
    // Served the list again, the panel reads the item again, and the detail that was closed stays closed.
    of.every = [others()];
    fireEvent.click(view.getByTestId("work-orders-reread"));
    await waitFor(() => expect(view.queryByTestId("work-order:operator:order-77")).toBeTruthy());
    await waitFor(() => expect(of.titleReads).toEqual(["item-9", "item-9"]));
    await quiet(view);
    expect(view.queryByTestId("work-order-detail:order-77")).toBeNull();
  });

  it("mock: drops what it held as an operator when the door no longer says that the caller is one: the orders of others go, the detail of one is closed for good, and what was read of its item is forgotten", async () => {
    const of = script({ door: OPERATOR, pending: [wireOrder()], every: [others()], titles: ITEM_WORDS });
    // One page: the same store of item words and the same keys before and after the door's word changes.
    const page = { readTitles: createWorkOrderItemTitles(), actKeys: new Map() };
    const view = await shown(of, page);
    await waitFor(() => expect(titleOf(rowOf(view, "operator:order-77"))).toBe("Ship the fix"));
    await detailOf(view, "operator:order-77");
    // The console read its experience again: the door says no longer that the caller is an operator.
    of.door = ALL;
    view.rerender(panelOf(of, page));
    await waitFor(() => expect(rowsOf(view)).toEqual(["work-order:acceptor:order-1"]));
    await quiet(view);
    expect(view.queryByTestId("work-order-detail:order-77")).toBeNull();
    // The list of every order is asked no more.
    expect(of.reads.slice(4).some((asked) => asked.list === "all")).toBe(false);
    // The door says it again: the list is read, the item is read again, and the detail stays closed.
    of.door = OPERATOR;
    view.rerender(panelOf(of, page));
    await waitFor(() => expect(view.queryByTestId("work-order:operator:order-77")).toBeTruthy());
    await waitFor(() => expect(of.titleReads).toEqual(["item-9", "item-9"]));
    await quiet(view);
    expect(view.queryByTestId("work-order-detail:order-77")).toBeNull();
  });

  /** One of the caller's own orders, about a work item the console holds no title for. */
  const own = () => wireOrder({ kind: "transfer", subject: { item: { item_id: "item-1", item_revision: 1 } } });
  const BOTH_WORDS = { ...ITEM_WORDS, "item-1": { title: "Count the vault", description: "Before the audit." } };
  const DENIED_ADMIN = gatewayError(-32030, "access_denied", "access denied: runtime.admin");
  /** The page rests: whatever was due has run. */
  const rested = () => act(async () => { await new Promise((resolve) => setTimeout(resolve, 300)); });
  const sorted = (values: readonly string[]) => [...values].sort();

  it("mock: names the caller's own order by its item again after a next page of the list of every order is refused for access, also where no order of that list was about another item", async () => {
    const of = script({
      door: OPERATOR,
      pending: [own()],
      // Every order of the team: the caller's own, and one of two members that is about no item.
      every: (cursor?: string) => {
        if (cursor === undefined) return { orders: [own(), foreign()], next_cursor: "c-2" };
        throw DENIED_ADMIN;
      },
      titles: BOTH_WORDS,
    });
    const view = await shown(of);
    await waitFor(() => expect(titleOf(rowOf(view, "acceptor:order-1"))).toBe("Count the vault"));
    expect(of.titleReads).toEqual(["item-1"]);
    fireEvent.click(view.getByTestId("work-orders-more"));
    await waitFor(() => expect(view.queryByTestId("work-order:operator:order-77")).toBeNull());
    // What was read as an operator is forgotten, and the item of the caller's own order is read again as the
    // caller's, right behind the refused page: the order is named by its item, not by a neutral word.
    await waitFor(() => expect(of.titleReads).toEqual(["item-1", "item-1"]));
    await waitFor(() => expect(titleOf(rowOf(view, "acceptor:order-1"))).toBe("Count the vault"));
    // Once: nothing more is read while the page rests.
    await rested();
    expect(of.titleReads).toEqual(["item-1", "item-1"]);
    expect(titleOf(rowOf(view, "acceptor:order-1"))).toBe("Count the vault");
  });

  it("mock: names the caller's own order by its item again after a reread of the list of every order is refused for access", async () => {
    const of = script({ door: OPERATOR, pending: [own()], every: [own(), foreign()], titles: BOTH_WORDS });
    const view = await shown(of);
    await waitFor(() => expect(titleOf(rowOf(view, "acceptor:order-1"))).toBe("Count the vault"));
    of.every = { reject: DENIED_ADMIN };
    fireEvent.click(view.getByTestId("work-orders-reread"));
    await waitFor(() => expect(view.queryByTestId("work-order:operator:order-77")).toBeNull());
    await quiet(view);
    await waitFor(() => expect(of.titleReads).toEqual(["item-1", "item-1"]));
    await waitFor(() => expect(titleOf(rowOf(view, "acceptor:order-1"))).toBe("Count the vault"));
    await rested();
    expect(of.titleReads).toEqual(["item-1", "item-1"]);
  });

  it("mock: keeps nothing it read as an operator when the door no longer says that the caller is one: the page's store forgets the item of an order of others, and the caller's own order is named by its item from a read of its own", async () => {
    const of = script({ door: OPERATOR, pending: [own()], every: [own(), others()], titles: BOTH_WORDS });
    // One page: the store the app keeps for one caller and one team, and the same keys, whatever the door says.
    const store = createWorkOrderItemTitles();
    const page = { readTitles: store, actKeys: new Map() };
    const view = await shown(of, page);
    await waitFor(() => expect(titleOf(rowOf(view, "operator:order-77"))).toBe("Ship the fix"));
    await waitFor(() => expect(titleOf(rowOf(view, "acceptor:order-1"))).toBe("Count the vault"));
    expect(sorted(of.titleReads)).toEqual(["item-1", "item-9"]);
    await detailOf(view, "operator:order-77");

    // The capabilities are read again and name the list of every order no more.
    of.door = ALL;
    view.rerender(panelOf(of, page));
    await waitFor(() => expect(rowsOf(view)).toEqual(["work-order:acceptor:order-1"]));
    await quiet(view);
    expect(view.queryByTestId("work-order-detail:order-77")).toBeNull();
    // The words of the other order's item are in the store no more, and the own order's item is read again.
    await waitFor(() => expect(sorted(of.titleReads)).toEqual(["item-1", "item-1", "item-9"]));
    await waitFor(() => expect(titleOf(rowOf(view, "acceptor:order-1"))).toBe("Count the vault"));
    expect([store.titleOf("item-9"), store.descriptionOf("item-9")]).toEqual([undefined, undefined]);
    await rested();
    expect(sorted(of.titleReads)).toEqual(["item-1", "item-1", "item-9"]);

    // The door says operator again: the other order's item is read again, and its detail does not open by itself.
    of.door = OPERATOR;
    view.rerender(panelOf(of, page));
    await waitFor(() => expect(view.queryByTestId("work-order:operator:order-77")).toBeTruthy());
    await waitFor(() => expect(sorted(of.titleReads)).toEqual(["item-1", "item-1", "item-9", "item-9"]));
    await quiet(view);
    expect(view.queryByTestId("work-order-detail:order-77")).toBeNull();
  });

  it("mock: a panel built again over the page's store keeps nothing an earlier one read as an operator, when the list of every order is refused at its first read", async () => {
    const of = script({ door: OPERATOR, pending: [own()], every: [own(), others()], titles: BOTH_WORDS });
    // The store the app keeps for one caller and one team, for the session of the page: it outlives a panel.
    const store = createWorkOrderItemTitles();
    const first = await shown(of, { readTitles: store });
    await waitFor(() => expect(titleOf(rowOf(first, "operator:order-77"))).toBe("Ship the fix"));
    await waitFor(() => expect(titleOf(rowOf(first, "acceptor:order-1"))).toBe("Count the vault"));
    expect(sorted(of.titleReads)).toEqual(["item-1", "item-9"]);
    // The pane is closed. The caller is an operator no more; the door's word is as it was (the capabilities were
    // not read again). The pane is opened again.
    first.unmount();
    of.every = { reject: DENIED_ADMIN };
    const second = await shown(of, { readTitles: store });
    expect(rowsOf(second)).toEqual(["work-order:acceptor:order-1"]);
    // Nothing read as an operator is kept: the other order's item is in the store no more, and the own order's
    // item is read again, as the caller's.
    await waitFor(() => expect(sorted(of.titleReads)).toEqual(["item-1", "item-1", "item-9"]));
    await waitFor(() => expect(titleOf(rowOf(second, "acceptor:order-1"))).toBe("Count the vault"));
    expect([store.titleOf("item-9"), store.descriptionOf("item-9")]).toEqual([undefined, undefined]);
    // A second refused read finds nothing to drop and reads nothing twice.
    fireEvent.click(second.getByTestId("work-orders-reread"));
    await waitFor(() => expect(of.reads).toHaveLength(12));
    await quiet(second);
    await rested();
    expect(sorted(of.titleReads)).toEqual(["item-1", "item-1", "item-9"]);
  });

  it("mock: keeps the list of every order as it is shown when its next page gets no answer: its rows, the open detail and what was read of an item stay, and the next page is offered again", async () => {
    let lost = true;
    const of = script({
      door: OPERATOR,
      pending: [wireOrder()],
      every: (cursor?: string) => {
        if (cursor === undefined) return { orders: [others()], next_cursor: "c-2" };
        if (lost) throw new Error("timed out");
        return { orders: [foreign({ id: "order-78" })], next_cursor: null };
      },
      titles: ITEM_WORDS,
    });
    const view = await shown(of);
    await waitFor(() => expect(titleOf(rowOf(view, "operator:order-77"))).toBe("Ship the fix"));
    await detailOf(view, "operator:order-77");
    fireEvent.click(view.getByTestId("work-orders-more"));
    expect((await view.findByTestId("work-orders-more-unread")).textContent).toBe("The next work orders could not be read.");
    // Nothing that was shown is taken away for a read that got no answer.
    expect(rowsOf(view).sort()).toEqual(["work-order:acceptor:order-1", "work-order:operator:order-77"]);
    expect(view.queryByTestId("work-order-detail:order-77")).toBeTruthy();
    expect(titleOf(rowOf(view, "operator:order-77"))).toBe("Ship the fix");
    expect(view.queryByTestId("work-orders-filter:mine")).toBeTruthy();
    // The way to the next page stays, from the same cursor, and the page is added once it is read.
    lost = false;
    fireEvent.click(view.getByTestId("work-orders-more"));
    await waitFor(() => expect(view.queryByTestId("work-order:operator:order-78")).toBeTruthy());
    expect(of.cursors.filter((cursor) => cursor !== undefined)).toEqual(["c-2", "c-2"]);
    expect(view.queryByTestId("work-order-detail:order-77")).toBeTruthy();
    expect(of.titleReads).toEqual(["item-9"]);
  });

  it("mock: says a next page of one of the caller's own lists that is refused for access as a first read's refusal: what that list showed is gone, and the panel says the list may be incomplete", async () => {
    const DENIED = gatewayError(-32030, "access_denied", "access denied: workgraph.view");
    const of = script({ pending: [wireOrder()], taken: twoPages(() => { throw DENIED; }) });
    const view = await shown(of);
    expect(rowsOf(view).sort()).toEqual(["work-order:acceptor:order-1", "work-order:acceptor:order-5"]);
    fireEvent.click(view.getByTestId("work-orders-more"));
    await waitFor(() => expect(rowsOf(view)).toEqual(["work-order:acceptor:order-1"]));
    expect(view.getByTestId("work-orders-partial-text").textContent)
      .toBe("Some work orders could not be read, so this list may be incomplete. The host's access settings do not let you see these work orders.");
    expect(view.queryByTestId("work-orders-more")).toBeNull();
    expect(view.queryByTestId("work-orders-more-unread")).toBeNull();
  });

  it("mock: shows an order that two answers carry as its newest read", async () => {
    const of = script({ door: OPERATOR, taken: [wireOrder({ state: "accepted", version: 4 })], every: [wireOrder({ state: "closed", version: 5, closure: { outcome: "failed", evidence: [] } })] });
    const view = await shown(of);
    expect(rowsOf(view)).toEqual(["work-order:acceptor:order-1"]);
    expect(rowOf(view, "acceptor:order-1").getAttribute("data-mark")).toBe("closed");
    expect(actionsOf(await detailOf(view, "acceptor:order-1"))).toEqual([]);
  });
});

describe("mock: the actions of a party", () => {
  it("mock: accepts with the version that was shown and the key of the act, says so, and reads the lists again", async () => {
    const of = script({ pending: [wireOrder()] });
    const view = await shown(of);
    await detailOf(view, "acceptor:order-1");
    of.pending = [];
    of.taken = [wireOrder({ state: "accepted", version: 4 })];
    fireEvent.click(view.getByTestId(ACCEPT));
    await waitFor(() => expect(of.writes).toHaveLength(1));
    expect(of.writes[0]).toEqual({ write: "accept", params: { order_id: "order-1", expected_version: 3, operation_key: "key-1" } });
    await waitFor(() => expect(of.reads).toHaveLength(6));
    expect(await saidAt(view, "acceptor:order-1")).toBe("Accepted. You hold the item under this work order.");
    // The detail stays on the order, which is now the caller's to close.
    await quiet(view);
    expect(actionsOf(view.getByTestId("work-order-detail:order-1"))).toEqual(["Close with evidence"]);
    expect(within(view.getByTestId("work-order-detail:order-1")).getByTestId("work-order-detail-parties").textContent).toBe("Offered by Ana Lima, taken by you");
  });

  it("focuses a decline note, prevents a conflicting acceptance and cancels just the form with Escape", async () => {
    const of = script({ pending: [wireOrder()] });
    const view = await shown(of);
    await detailOf(view, "acceptor:order-1");
    const trigger = view.getByTestId("work-order-action:acceptor:order-1:decline");
    fireEvent.click(trigger);
    const note = view.getByTestId("work-order-decline-note:acceptor:order-1");
    expect(document.activeElement).toBe(note);
    const accept = view.getByTestId("work-order-action:acceptor:order-1:accept") as HTMLButtonElement;
    expect(accept.disabled).toBe(true);
    fireEvent.click(accept);
    fireEvent.keyDown(note, { key: "Escape", isComposing: true });
    expect(note.isConnected).toBe(true);
    fireEvent.keyDown(note, { key: "Escape" });
    expect(document.activeElement).toBe(trigger);
    expect(accept.disabled).toBe(false);
    expect(of.writes).toEqual([]);
  });

  it("requires a review before sending a draft on a different version of the order", async () => {
    const of = script({ pending: [wireOrder()], next: { answer: committed("declined") } });
    const view = await shown(of);
    await detailOf(view, "acceptor:order-1");
    fireEvent.click(view.getByTestId("work-order-action:acceptor:order-1:decline"));
    const note = view.getByTestId("work-order-decline-note:acceptor:order-1") as HTMLTextAreaElement;
    fireEvent.change(note, { target: { value: "Check with dispatch." } });
    of.pending = [wireOrder({ version: 5 })];
    fireEvent.click(view.getByTestId("work-orders-reread"));
    await quiet(view);
    const send = view.getByTestId("work-order-decline-send:acceptor:order-1") as HTMLButtonElement;
    expect(send.disabled).toBe(true);
    fireEvent.click(send);
    fireEvent.click(within(view.getByTestId("work-orders-version-changed")).getByRole("button"));
    expect(note.value).toBe("Check with dispatch.");
    expect(of.writes).toEqual([]);
    expect(send.disabled).toBe(false);
    fireEvent.click(send);
    await waitFor(() => expect(of.writes).toHaveLength(1));
    expect(of.writes[0].params).toMatchObject({ expected_version: 5, reason: { note: "Check with dispatch." } });
    await quiet(view);
  });

  it("mock: declines with a note", async () => {
    const of = script({ pending: [wireOrder()], next: { answer: committed("declined") } });
    const view = await shown(of);
    await detailOf(view, "acceptor:order-1");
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
    await detailOf(view, "acceptor:order-1");
    fireEvent.click(view.getByTestId("work-order-action:acceptor:order-1:close"));
    // The field says what it takes: the ids of evidence recorded on the item.
    const form = view.getByTestId("work-order-close:acceptor:order-1");
    expect([...form.querySelectorAll("label > span")].map((label) => label.textContent)).toEqual([
      "How the work ended",
      "Evidence IDs recorded on the item",
      "Result for the offerer (optional)",
    ]);
    expect(view.getByTestId("work-order-close-evidence:acceptor:order-1").getAttribute("placeholder")).toBe("One evidence ID per line");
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
    expect(titleOf(row)).toBe("Ship the fix");
    expect(partiesOf(row)).toBe("Offered by you to Scout, the reviewer");
    const detail = await detailOf(view, "offerer:order-1");
    expect(actionsOf(detail)).toEqual(["Withdraw"]);
    expect(view.queryByTestId("work-order-withheld:offerer:order-1")).toBeNull();
    expect([...detail.querySelectorAll(".cc-tech")].some((technical) => technical.textContent?.includes("item-7"))).toBe(true);
    fireEvent.click(view.getByTestId("work-order-action:offerer:order-1:withdraw"));
    await waitFor(() => expect(of.writes).toHaveLength(1));
    expect(of.writes[0]).toEqual({ write: "withdraw", params: { order_id: "order-1", expected_version: 2, operation_key: "key-1" } });
    expect(await saidAt(view, "offerer:order-1")).toBe("Withdrawn. The offer no longer stands.");
  });

  it("mock: offers no withdrawal of an offer the other team decides, and says so", async () => {
    const abroad = { kind: "counterpart", exchange: "partners", generation: 2, party_ref: "x" };
    const of = script({ offered: [wireOrder({ acceptor: abroad }), wireOrder({ id: "order-2" })] });
    const view = await shown(of);
    expect(actionsOf(await detailOf(view, "offerer:order-1"))).toEqual([]);
    expect(view.getByTestId("work-order-withheld:offerer:order-1").textContent).toBe("The other team decides this offer on its own side: it cannot be withdrawn here.");
    expect(partiesOf(rowOf(view, "offerer:order-1"))).toBe("Offered by you to Another team");
    // An offer to this team's own member keeps its withdrawal.
    expect(actionsOf(await detailOf(view, "offerer:order-2"))).toEqual(["Withdraw"]);
    expect(view.queryByTestId("work-order-withheld:offerer:order-2")).toBeNull();
    expect(of.writes).toEqual([]);
  });

  it("mock: offers no acceptance of an order it cannot read: declining stays, and the detail says why", async () => {
    const WITHHELD = "This console cannot read what this work order asks or who its parties are, so it cannot be accepted here. It can be declined.";
    const unread = [wireOrder({ kind: "lend" }), wireOrder({ id: "order-2", subject: { bundle: ["a"] } }), wireOrder({ id: "order-3", offerer: { kind: "guild" } }), wireOrder({ id: "order-4" })];
    const of = script({ pending: unread, next: { answer: committed("declined", "order-2") } });
    const view = await shown(of);
    for (const id of ["order-1", "order-2", "order-3"]) {
      expect(actionsOf(await detailOf(view, `acceptor:${id}`)), id).toEqual(["Decline"]);
      expect(view.getByTestId(`work-order-withheld:acceptor:${id}`).textContent, id).toBe(WITHHELD);
      expect(view.queryByTestId(`work-order-action:acceptor:${id}:accept`), id).toBeNull();
    }
    expect(titleOf(rowOf(view, "acceptor:order-2"))).toBe("Work this console cannot read");
    // An order it can read is accepted as ever.
    expect(actionsOf(await detailOf(view, "acceptor:order-4"))).toEqual(["Accept", "Decline"]);
    expect(view.queryByTestId("work-order-withheld:acceptor:order-4")).toBeNull();
    // Declining it is a write like any other.
    await detailOf(view, "acceptor:order-2");
    fireEvent.click(view.getByTestId("work-order-action:acceptor:order-2:decline"));
    fireEvent.click(view.getByTestId("work-order-decline-send:acceptor:order-2"));
    await waitFor(() => expect(of.writes).toHaveLength(1));
    expect(of.writes[0]).toEqual({ write: "decline", params: { order_id: "order-2", expected_version: 3, operation_key: "key-1", reason: { code: "unspecified" } } });
    expect(await saidAt(view, "acceptor:order-2")).toBe("Declined.");
    // A read-only console says of itself that nothing can be changed, and no second line.
    cleanup();
    const quietly = await shown(script({ door: { readOnly: true }, pending: [wireOrder({ kind: "lend" })] }));
    await detailOf(quietly, "acceptor:order-1");
    expect(quietly.queryByTestId("work-order-withheld:acceptor:order-1")).toBeNull();
    expect(quietly.getByTestId("work-order-no-action:acceptor:order-1").textContent).toBe(READ_ONLY_WORDS);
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
    expect(actionsOf(await detailOf(view, "offerer:order-2"))).toEqual(["End it if the holder is gone"]);
    expect(view.getByTestId("work-order-action-hint:offerer:order-2:sever").textContent)
      .toBe("Ask the host to check the holder. It decides from the seat and item as they stand now.");
    // The read carries no seat for this holder: nothing is offered. The holder's own side never ends its order this way.
    expect(actionsOf(await detailOf(view, "offerer:order-3"))).toEqual([]);
    expect(actionsOf(await detailOf(view, "acceptor:order-4"))).toEqual([]);
    expect(actionsOf(await detailOf(view, "offerer:order-1"))).toEqual(["End this work order"]);
    expect(view.queryByTestId("work-order-action-hint:offerer:order-1:sever")).toBeNull();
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
      await detailOf(view, "offerer:order-1");
      fireEvent.click(await view.findByTestId("work-order-action:offerer:order-1:sever"));
      await press(view, of, "work-order-sever-send:offerer:order-1", "offerer:order-1");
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
    await detailOf(view, "offerer:order-1");
    fireEvent.click(view.getByTestId("work-order-action:offerer:order-1:sever"));
    expect(of.writes).toEqual([]);
    // The second step is a question to the host, not a promise.
    expect(view.getByTestId("work-order-sever-words:offerer:order-1").textContent)
      .toBe("The host will check whether this order can be ended. Ending it cannot be taken back.");
    expect(view.getByTestId(SEND).textContent).toBe("Ask the host to end it");
    await press(view, of, SEND, "offerer:order-1");
    expect(await saidAt(view, "offerer:order-1")).toBe("The work order is not in the state this needs, so this was not taken. The work orders are being read again: see how it stands now.");
    await settled(view, of);
    expect(of.reads).toHaveLength(6);
    // The refusal names no cause. The lists are read again.
    of.next = { error: refused("authority_not_live", "the authority for this order input is not current") };
    fireEvent.click(await view.findByTestId("work-order-action:offerer:order-1:sever"));
    await press(view, of, SEND, "offerer:order-1");
    expect(await saidAt(view, "offerer:order-1")).toBe("The host did not take this, and answers with the one answer it gives for several causes: it does not say which. Nothing was changed.");
    await settled(view, of);
    expect(of.reads).toHaveLength(9);
  });

  it("mock: offers no end of an order held on the other side of an exchange, and says so", async () => {
    const view = await shown(script({ offered: [wireOrder({ state: "accepted", standing: "holder_lapsed_unobserved", acceptor: { kind: "counterpart", exchange: "x-1", generation: 1, party_ref: "p" } })] }));
    expect(actionsOf(await detailOf(view, "offerer:order-1"))).toEqual([]);
    expect(view.getByTestId("work-order-withheld:offerer:order-1").textContent).toBe("This work order is held on the other side of an exchange: it cannot be ended here.");
  });

  it("mock: offers each side its own actions on a console that may write, and says nothing of the door", async () => {
    const view = await shown(script({ pending: [wireOrder()], offered: [wireOrder({ id: "order-2" })], taken: [wireOrder({ id: "order-3", state: "accepted" })] }));
    expect(actionsOf(await detailOf(view, "acceptor:order-1"))).toEqual(["Accept", "Decline"]);
    expect(actionsOf(await detailOf(view, "offerer:order-2"))).toEqual(["Withdraw"]);
    expect(actionsOf(await detailOf(view, "acceptor:order-3"))).toEqual(["Close with evidence"]);
    expect(view.container.querySelectorAll("[data-testid^='work-order-no-action:']")).toHaveLength(0);
    expect(view.container.querySelectorAll("[data-testid^='work-order-withheld:']")).toHaveLength(0);
  });

  it("mock: offers no write where the caller may see work orders and not change them, and says that, not read-only", async () => {
    const of = script({ door: { readOnly: false, writes: false }, pending: [wireOrder()], offered: [wireOrder({ id: "order-2" })], taken: [wireOrder({ id: "order-3", state: "accepted" })] });
    const view = await shown(of);
    const SAYS = "You can see work orders here, but the host's access settings do not let you change them.";
    for (const at of ["acceptor:order-1", "offerer:order-2", "acceptor:order-3"]) {
      await detailOf(view, at);
      expect(view.getByTestId(`work-order-no-action:${at}`).textContent).toBe(SAYS);
    }
    expect(view.container.querySelectorAll("[data-testid^='work-order-action:']")).toHaveLength(0);
    expect(of.writes).toEqual([]);
  });

  it("mock: offers no write where the door does not say the console may write, or is not there at all, and still shows the orders", async () => {
    for (const door of [{ readOnly: true }, {}, { readOnly: "false" }, undefined, null] as unknown as WorkOrderDoor[]) {
      const of = script({
        door,
        pending: [wireOrder()],
        offered: [wireOrder({ id: "order-2", state: "accepted", acceptor: SEATED }), wireOrder({ id: "order-3", state: "accepted", standing: "holder_lapsed_unobserved" })],
      });
      const view = await shown(of);
      // The orders are read and shown; nothing can be done to them, the end of an accepted order included.
      expect(titleOf(rowOf(view, "acceptor:order-1"))).toBe("Review the release notes");
      for (const at of ["acceptor:order-1", "offerer:order-2", "offerer:order-3"]) {
        await detailOf(view, at);
        expect(view.getByTestId(`work-order-no-action:${at}`).textContent).toBe(READ_ONLY_WORDS);
      }
      expect(view.container.querySelectorAll("[data-testid^='work-order-action:']")).toHaveLength(0);
      expect(of.writes).toEqual([]);
      cleanup();
    }
  });

  it("mock: takes no second press while the lists are being read again after an answer", async () => {
    const held: { release?: () => void } = {};
    const of = script({ pending: [wireOrder()] });
    const view = await shown(of);
    await detailOf(view, "acceptor:order-1");
    // The next read of the waiting offers is held back.
    of.pending = () => new Promise((resolve) => { held.release = () => resolve({ orders: [wireOrder()], next_cursor: null }); });
    fireEvent.click(view.getByTestId(ACCEPT));
    await waitFor(() => expect(of.reads).toHaveLength(6));
    await waitFor(() => expect(view.getByTestId("work-orders").getAttribute("aria-busy")).toBe("true"));
    expect((view.getByTestId(ACCEPT) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(view.getByTestId(ACCEPT));
    expect(of.writes).toHaveLength(1);
    // What is shown stays shown while it is read again.
    expect(rowsOf(view)).toEqual(["work-order:acceptor:order-1"]);
    held.release?.();
    await quiet(view);
    expect((view.getByTestId(ACCEPT) as HTMLButtonElement).disabled).toBe(false);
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
    await press(view, of, "work-order-action:acceptor:order-2:accept", "acceptor:order-2");
    // Another action on the first order is another act too.
    of.next = { error: new Error("timed out") };
    await settled(view, of);
    await detailOf(view, "acceptor:order-1");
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
});

describe("mock: what the panel says of an answer", () => {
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
      await detailOf(view, "acceptor:order-1");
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

  it("mock: keeps what was said of an order that is no longer listed, until the lists are read again by hand", async () => {
    const of = script({ pending: [wireOrder()], taken: [wireOrder({ id: "order-2", state: "accepted" })], next: { error: refused("order_not_found", "no such work order") } });
    const view = await shown(of);
    expect(view.queryByTestId("work-orders-said-unlisted")).toBeNull();
    await detailOf(view, "acceptor:order-1");
    // The next read lists the order no longer.
    of.pending = [];
    fireEvent.click(view.getByTestId(ACCEPT));
    await waitFor(() => expect(of.writes).toHaveLength(1));
    await settled(view, of);
    // Its row and its detail are gone; what was said of it is not.
    expect(view.queryByTestId("work-order:acceptor:order-1")).toBeNull();
    expect(view.queryByTestId("work-order-detail:order-1")).toBeNull();
    const unlisted = await view.findByTestId("work-orders-said-unlisted");
    expect(within(unlisted).getByTestId("work-order-said-text:acceptor:order-1").textContent).toBe("The work order was not found, or you are no party of it. Nothing was changed.");
    expect(within(unlisted).getByTestId("work-order-said-details:acceptor:order-1").textContent).toContain("no such work order");
    // A person who reads again has seen it: it goes.
    fireEvent.click(view.getByTestId("work-orders-reread"));
    await waitFor(() => expect(of.reads).toHaveLength(9));
    await quiet(view);
    expect(view.queryByTestId("work-orders-said-unlisted")).toBeNull();
    expect(view.queryByTestId("work-order-said-text:acceptor:order-1")).toBeNull();
  });

  it("mock: keeps what was said in the order's detail while the order is listed, also when the lists are read again by hand", async () => {
    const of = script({ pending: [wireOrder()], next: { error: refused("not_intended_acceptor") } });
    const view = await shown(of);
    await press(view, of, ACCEPT);
    await settled(view, of);
    const said = () => within(view.getByTestId("work-order-detail:order-1")).getByTestId("work-order-said-text:acceptor:order-1").textContent;
    expect(said()).toBe("This work order was not offered to you. Nothing was changed.");
    expect(view.queryByTestId("work-orders-said-unlisted")).toBeNull();
    fireEvent.click(view.getByTestId("work-orders-reread"));
    await waitFor(() => expect(of.reads).toHaveLength(9));
    await quiet(view);
    expect(said()).toBe("This work order was not offered to you. Nothing was changed.");
    // It stays with the order while its detail is closed, and is there when it is opened again.
    fireEvent.click(view.getByTestId("work-order-detail-close"));
    expect(view.queryByTestId("work-order-said-text:acceptor:order-1")).toBeNull();
    await detailOf(view, "acceptor:order-1");
    expect(said()).toBe("This work order was not offered to you. Nothing was changed.");
  });
});

describe("mock: the title of an order's work item", () => {
  /** An order about the work item `itemId`. */
  const about = (itemId: string, members: Wire = {}) => wireOrder({ kind: "transfer", subject: { item: { item_id: itemId, item_revision: 2 } }, ...members });
  /** A read the row answers when it chooses. */
  function held() {
    const answers: Array<(title: string | null) => void> = [];
    return { answers, read: () => new Promise<string | null>((resolve) => { answers.push(resolve); }) };
  }

  it("mock: names an order by the title the console holds of its item, and asks the gateway for no item", async () => {
    const of = script({ offered: [about("item-7")], titles: {} });
    const view = await shown(of);
    expect(titleOf(rowOf(view, "offerer:order-1"))).toBe("Ship the fix");
    expect(of.titleReads).toEqual([]);
  });

  it("mock: reads the title of an item the console holds none of, once, and names the order by it in the list and in the detail", async () => {
    const reading = held();
    const of = script({ offered: [about("item-9")], titles: { "item-9": reading.read } });
    const titles = createWorkOrderItemTitles();
    const view = await shown(of, { readTitles: titles });
    // Until the gateway answers, a neutral word: never the item's id.
    await waitFor(() => expect(of.titleReads).toEqual(["item-9"]));
    expect(titleOf(rowOf(view, "offerer:order-1"))).toBe("A work item");
    reading.answers[0]("Count the vault");
    await waitFor(() => expect(titleOf(rowOf(view, "offerer:order-1"))).toBe("Count the vault"));
    const detail = await detailOf(view, "offerer:order-1");
    expect(detail.textContent).toContain("Count the vault");
    expect(detail.textContent).not.toContain("A work item");

    // The lists are read again: the item is not.
    fireEvent.click(view.getByTestId("work-orders-reread"));
    await waitFor(() => expect(of.reads).toHaveLength(6));
    await quiet(view);
    expect(titleOf(rowOf(view, "offerer:order-1"))).toBe("Count the vault");
    expect(of.titleReads).toEqual(["item-9"]);

    // A panel that is opened again in the same session of the page reads nothing of the item, and shows its title at once.
    cleanup();
    const again = script({ offered: [about("item-9")], titles: { "item-9": "Another answer" } });
    const reopened = await shown(again, { readTitles: titles });
    expect(titleOf(rowOf(reopened, "offerer:order-1"))).toBe("Count the vault");
    expect(again.titleReads).toEqual([]);
  });

  it("mock: keeps the neutral word where the gateway gives no title, and does not ask again", async () => {
    const of = script({ offered: [about("item-9")], titles: { "item-9": null } });
    const view = await shown(of);
    await waitFor(() => expect(of.titleReads).toEqual(["item-9"]));
    fireEvent.click(view.getByTestId("work-orders-reread"));
    await waitFor(() => expect(of.reads).toHaveLength(6));
    await quiet(view);
    expect(titleOf(rowOf(view, "offerer:order-1"))).toBe("A work item");
    expect(of.titleReads).toEqual(["item-9"]);
    // The id is a technical detail of the order, as before.
    const detail = await detailOf(view, "offerer:order-1");
    expect(detail.querySelector(".cc-tech")?.textContent).toContain("item-9");
  });

  it("mock: asks again only with the next read of the lists where a read of an item got no answer: not when a filter changes, and not when the detail opens", async () => {
    const titles: Record<string, unknown> = { "item-9": { reject: new Error("no answer") } };
    const of = script({ offered: [about("item-9")], titles });
    const view = await shown(of);
    await waitFor(() => expect(of.titleReads).toEqual(["item-9"]));
    await quiet(view);
    expect(titleOf(rowOf(view, "offerer:order-1"))).toBe("A work item");
    // Nothing asks again on its own, and no act that reads no list does.
    fireEvent.click(view.getByTestId("work-orders-filter:waiting"));
    fireEvent.click(view.getByTestId("work-orders-filter:waiting"));
    await detailOf(view, "offerer:order-1");
    fireEvent.click(view.getByTestId("work-order-detail-close"));
    await quiet(view);
    expect(of.titleReads).toEqual(["item-9"]);

    titles["item-9"] = "Count the vault";
    fireEvent.click(view.getByTestId("work-orders-reread"));
    await waitFor(() => expect(titleOf(rowOf(view, "offerer:order-1"))).toBe("Count the vault"));
    expect(of.titleReads).toEqual(["item-9", "item-9"]);
  });

  it("mock: asks for an item once though two orders are about it, and for no item of an order about new work", async () => {
    const of = script({
      door: OPERATOR,
      offered: [about("item-9")],
      every: [about("item-9"), about("item-9", { id: "order-2" }), about("item-7", { id: "order-3" }), wireOrder({ id: "order-4" })],
      titles: { "item-9": "Count the vault" },
    });
    const view = await shown(of);
    await waitFor(() => expect(titleOf(rowOf(view, "operator:order-2"))).toBe("Count the vault"));
    expect(titleOf(rowOf(view, "offerer:order-1"))).toBe("Count the vault");
    expect(titleOf(rowOf(view, "operator:order-3"))).toBe("Ship the fix");
    expect(titleOf(rowOf(view, "operator:order-4"))).toBe("Review the release notes");
    expect(of.titleReads).toEqual(["item-9"]);
  });

  it("mock: asks for the items of every listed order right behind a read of the lists, and for none when a filter changes or a detail opens", async () => {
    const of = script({ offered: [about("item-9")], titles: { "item-9": "Count the vault", "item-10": "Lock the door" } });
    const view = await shown(of);
    await waitFor(() => expect(titleOf(rowOf(view, "offerer:order-1"))).toBe("Count the vault"));

    // The list shows only what waits for an answer; an ended order about another item comes with the next read.
    // Its item is read with that read, though the filter hides the order.
    fireEvent.click(view.getByTestId("work-orders-filter:waiting"));
    of.offered = [about("item-9"), about("item-10", { id: "order-2", state: "withdrawn", terminal_at: "2030-12-31T12:00:00Z" })];
    fireEvent.click(view.getByTestId("work-orders-reread"));
    await waitFor(() => expect(of.titleReads).toEqual(["item-9", "item-10"]));
    await waitFor(() => expect(of.reads).toHaveLength(6));
    await quiet(view);
    expect(rowsOf(view)).toEqual(["work-order:offerer:order-1"]);

    // The filter comes off: the order is shown under its item's title, and nothing was asked for it.
    fireEvent.click(view.getByTestId("work-orders-filter:waiting"));
    expect(titleOf(rowOf(view, "offerer:order-2"))).toBe("Lock the door");
    // Its detail opens: nothing is asked either.
    await detailOf(view, "offerer:order-2");
    await quiet(view);
    expect(of.titleReads).toEqual(["item-9", "item-10"]);
    expect(of.reads).toHaveLength(6);
  });

  it("mock: says what the work of an order about an item is in its detail: the item's description, read once when the detail opens, also where the console holds the item's title", async () => {
    const of = script({
      offered: [about("item-7", { state: "accepted" }), about("item-9", { id: "order-2", state: "accepted" })],
      titles: {
        "item-7": { title: "A title the gateway holds", description: "Cut the release branch first." },
        "item-9": { title: "Count the vault", description: null },
      },
    });
    const view = await shown(of);
    // The list needs the title of the item the console holds none of, and nothing of the other.
    await waitFor(() => expect(titleOf(rowOf(view, "offerer:order-2"))).toBe("Count the vault"));
    expect(of.titleReads).toEqual(["item-9"]);

    // The detail of the order whose item the console titles: the item is read for its description.
    const detail = await detailOf(view, "offerer:order-1");
    await waitFor(() => expect(sectionLines(detail, "work-order-detail-work")).toEqual(["Cut the release branch first."]));
    expect(of.titleReads).toEqual(["item-9", "item-7"]);
    // The console's own title of the item stays the order's name.
    expect(titleOf(rowOf(view, "offerer:order-1"))).toBe("Ship the fix");
    expect(detail.textContent).not.toContain("A title the gateway holds");

    // Closed and opened again, and after another read of the lists: the item is not read again.
    fireEvent.click(view.getByTestId("work-order-detail-close"));
    await detailOf(view, "offerer:order-1");
    fireEvent.click(view.getByTestId("work-orders-reread"));
    await waitFor(() => expect(of.reads).toHaveLength(6));
    await quiet(view);
    expect(of.titleReads).toEqual(["item-9", "item-7"]);

    // An item that has no description: the detail has no section for the work.
    const other = await detailOf(view, "offerer:order-2");
    expect(within(other).queryByTestId("work-order-detail-work")).toBeNull();
    expect(of.titleReads).toEqual(["item-9", "item-7"]);
  });

  it("mock: asks a door that has no read of an item for none", async () => {
    const of = script({ offered: [about("item-9")] });
    const view = await shown(of);
    expect(titleOf(rowOf(view, "offerer:order-1"))).toBe("A work item");
    expect(of.titleReads).toEqual([]);
  });
});
