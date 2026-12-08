import React from "react";

import { createConsoleId } from "../lib/id";
import {
  CLOSE_OUTCOMES,
  WORK_ORDER_ANSWER_UNREADABLE,
  closeDraftProblem,
  emptyOfferDraft,
  offerClosedWords,
  offerRequest,
  offerStatedTimeWords,
  parseWorkOrderOutcome,
  parseWorkOrdersPage,
  workOrderActionRequest,
  workOrderActions,
  workOrderIdOf,
  workOrderNoActionWords,
  workOrderOperatorActions,
  workOrderOperatorDoor,
  workOrderOperatorSeverRequest,
  workOrdersUnavailableBy,
  OPERATOR_NOTHING_TO_END,
  parseWorkOrderRead,
  workOrderOutcomeWords,
  workOrderPartyWords,
  workOrderReadRefusalWords,
  workOrderRefusalOf,
  workOrderRefusalSettles,
  workOrderRefusalWords,
  workOrderShown,
  workOrderSubjectTitle,
  workOrderWithheldWords,
  workOrdersNotShownWords,
  type CloseDraft,
  type OfferDraft,
  type OfferField,
  type WorkOrderAction,
  type WorkOrderDoor,
  type WorkOrderParty,
  type WorkOrderRead,
  type WorkOrderRefusal,
  type WorkOrderSide,
  type WorkOrderWrite,
  type WorkOrdersPage,
} from "../lib/work-orders";
import {
  Button,
  EmptyState,
  LoadingState,
  Notice,
  StatusPill,
  TechnicalDetails,
  TechnicalId,
  formatAbsoluteTime,
  type Tone,
} from "../../../packages/console-components/src/panel-kit";

const TONE: Record<string, Tone> = { ok: "ok", warn: "warn", crit: "crit", neutral: "neutral" };

/** The lists the panel reads. Which side the caller is on is the question
 * asked here, and nothing else says it. */
export type WorkOrdersAsked =
  /** The offers that wait for the caller's answer. */
  | { list: "pending"; side: "acceptor" }
  /** The caller's orders on one side, whatever their state. */
  | { list: "mine"; side: WorkOrderSide };

/** What the panel needs of the gateway's order door. The panel sends
 * nothing else, and parses nothing but the answers of these two. */
export interface WorkOrdersApi {
  /** What this console's door takes: a read-only console sends no write. */
  door: WorkOrderDoor;
  /** Read one of the caller's lists: its first page, or the page that
   * starts at `cursor` (the cursor an earlier answer of the same list
   * gave). Resolves with the gateway's answer as it is; rejects with the
   * transport's error. */
  read: (asked: WorkOrdersAsked, cursor?: string) => Promise<unknown>;
  /** Send an offer or an action. Resolves with the gateway's answer as it
   * is; rejects with the transport's error. */
  send: (write: WorkOrderWrite, params: Record<string, unknown>) => Promise<unknown>;
  /** Read one order by its id (the door answers any order of the team to
   * an operator, and only the caller's own to anyone else). Absent where
   * the host of the panel does not serve it: the operator's form is then
   * not shown. */
  readOne?: (orderId: string) => Promise<unknown>;
}

/** What the operator's form holds of the order it read by an id. */
type OperatorLoad =
  | { kind: "idle" }
  | { kind: "reading" }
  | { kind: "order"; order: WorkOrderRead }
  | { kind: "refused"; refusal: WorkOrderRefusal }
  /** No answer, or one that is no order. */
  | { kind: "unreadable" };

/** A member the work can be offered to: its title first, its name in the
 * team as the detail the offer names. */
export interface WorkOrderMember {
  name: string;
  title: string;
}

/** An item the caller holds, for an offer that hands it over: its title,
 * and its revision as it was read. */
export interface WorkOrderHeldItem {
  id: string;
  title: string;
  revision: number;
}

type Load =
  | { kind: "reading" }
  /** What was read so far. `more` says how the read of the next page
   * stands, where one was asked for. */
  | { kind: "page"; page: WorkOrdersPage; more?: "reading" | "unread" }
  | { kind: "refused"; refusal: WorkOrderRefusal }
  /** No answer, or one that is no list. */
  | { kind: "unreadable" };

type Said = { tone: Tone; text: string; detail?: string };

const LISTS: readonly { key: string; asked: WorkOrdersAsked }[] = [
  { key: "pending", asked: { list: "pending", side: "acceptor" } },
  { key: "offered", asked: { list: "mine", side: "offerer" } },
  { key: "taken", asked: { list: "mine", side: "acceptor" } },
];

/** The actions that open a second step before anything is sent: a form,
 * or (for the end of an order, which cannot be taken back) a confirmation. */
type Stepped = "decline" | "close" | "sever";

function rowKey(order: WorkOrderRead, side: WorkOrderSide): string {
  return `${side}:${order.id}`;
}

function PartyLine({ label, party, memberTitle }: { label: string; party: WorkOrderParty; memberTitle: (ownerId: string) => string | undefined }): React.JSX.Element {
  return (
    <span className="work-orders__party">
      <span className="work-orders__party-label">{label}</span>
      <span className="work-orders__party-name">{workOrderPartyWords(party, memberTitle)}</span>
      {party.kind === "local" ? <TechnicalId value={party.ownerId} label="Owner" copy={false} className="work-orders__id" /> : null}
    </span>
  );
}

/** The keys of the acts the door has not answered yet, by act, each with
 * what its request carried. They are kept outside the panel so that a
 * panel that is closed and opened again sends the same act under the same
 * key. One store is for one signed-in caller on one page: the host of the
 * panel hands in its own where callers can change without a reload. A
 * reload of the page drops the store (see lib/work-orders.ts). */
export type WorkOrderActKeys = Map<string, { key: string; content: string }>;

const PAGE_ACT_KEYS: WorkOrderActKeys = new Map();

/**
 * Work orders: the offers that wait for the caller, the caller's own
 * orders, and a form to offer work.

 * An operator of the host (the door value says who is one; no read does)
 * may also end an order it is no party of. The door lists no such order,
 * so that starts from an id the operator already has: the form reads the
 * one order by its id, shows it, and offers its end behind the same two
 * steps, naming the version that was read.
 * Every word of a row is the model's
 * (lib/work-orders.ts); the panel shows what a read carries and nothing
 * else, and offers an action only where the model does. A write names the
 * version of the order that was shown and the key of its act, and every
 * answer is said: an outcome, a refusal in a sentence, or that the console
 * cannot say what came of it. After every answer the lists are read again.
 */
export function WorkOrdersPanel({
  api,
  members,
  heldItems = [],
  memberTitle = () => undefined,
  itemTitle = () => undefined,
  now = Date.now,
  newKey = () => createConsoleId("work-order"),
  actKeys = PAGE_ACT_KEYS,
}: {
  api: WorkOrdersApi;
  /** The members work can be offered to. */
  members: readonly WorkOrderMember[];
  /** The items the caller holds and may hand over. None: the form offers
   * new work only. */
  heldItems?: readonly WorkOrderHeldItem[];
  /** A title for an owner's id, where the console has one. */
  memberTitle?: (ownerId: string) => string | undefined;
  /** A title for an item's id, where the console has one. */
  itemTitle?: (itemId: string) => string | undefined;
  now?: () => number;
  newKey?: () => string;
  /** The keys of the unanswered acts of this caller; the page's own store
   * where none is handed in. */
  actKeys?: WorkOrderActKeys;
}): React.JSX.Element {
  const [loads, setLoads] = React.useState<Record<string, Load>>({});
  const [said, setSaid] = React.useState<Record<string, Said>>({});
  const [busy, setBusy] = React.useState<string | null>(null);
  const [opened, setOpened] = React.useState<{ row: string; action: Stepped } | null>(null);
  const [note, setNote] = React.useState("");
  const [close, setClose] = React.useState<CloseDraft>({ outcome: "completed", evidence: "" });
  const [offer, setOffer] = React.useState<OfferDraft>(emptyOfferDraft);
  // The time field as it was typed: the field shows what the draft holds.
  const [until, setUntil] = React.useState("");
  const [offerErrors, setOfferErrors] = React.useState<Partial<Record<OfferField, string>>>({});
  const [operatorId, setOperatorId] = React.useState("");
  const [operatorLoad, setOperatorLoad] = React.useState<OperatorLoad>({ kind: "idle" });
  const readOne = React.useRef(api.readOne);
  readOne.current = api.readOne;
  // One read by id at a time: an answer to an earlier id is dropped.
  const operatorTurn = React.useRef(0);
  const readOperatorOrder = React.useCallback((orderId: string) => {
    const ask = readOne.current;
    if (!ask) return;
    const mine = (operatorTurn.current += 1);
    const settle = (load: OperatorLoad) => { if (operatorTurn.current === mine) setOperatorLoad(load); };
    settle({ kind: "reading" });
    void ask(orderId).then(
      (answer) => {
        const order = parseWorkOrderRead(answer);
        // The answer must be the order that was asked for: another order's read is no answer to this id.
        settle(order && order.id === orderId ? { kind: "order", order } : { kind: "unreadable" });
      },
      (error) => {
        const refusal = workOrderRefusalOf(error);
        settle(refusal ? { kind: "refused", refusal } : { kind: "unreadable" });
      },
    );
  }, []);
  const read = React.useRef(api.read);
  read.current = api.read;
  // One read of each list at a time: an answer to an earlier question is dropped.
  const turn = React.useRef(0);
  const reload = React.useCallback(() => {
    const mine = (turn.current += 1);
    setLoads(Object.fromEntries(LISTS.map(({ key }) => [key, { kind: "reading" } as Load])));
    for (const { key, asked } of LISTS) {
      const settle = (load: Load) => { if (turn.current === mine) setLoads((before) => ({ ...before, [key]: load })); };
      void read.current(asked).then(
        (answer) => {
          const page = parseWorkOrdersPage(answer);
          settle(page ? { kind: "page", page } : { kind: "unreadable" });
        },
        (error) => {
          const refusal = workOrderRefusalOf(error);
          settle(refusal ? { kind: "refused", refusal } : { kind: "unreadable" });
        },
      );
    }
  }, []);
  React.useEffect(() => { reload(); }, [reload]);

  /** Read the next page of a list and add it to what is shown. */
  const showMore = (key: string, asked: WorkOrdersAsked) => {
    const load = loads[key];
    if (load?.kind !== "page" || !load.page.nextCursor || load.more === "reading") return;
    const mine = turn.current;
    const before = load.page;
    const settle = (next: Load) => { if (turn.current === mine) setLoads((all) => ({ ...all, [key]: next })); };
    settle({ kind: "page", page: before, more: "reading" });
    void read.current(asked, before.nextCursor).then(
      (answer) => {
        const page = parseWorkOrdersPage(answer, before);
        settle(page ? { kind: "page", page } : { kind: "page", page: before, more: "unread" });
      },
      () => settle({ kind: "page", page: before, more: "unread" }),
    );
  };

  // The key of each act that the door has not answered yet. An act is one
  // thing a person does to one order (or one offer) with one content: its
  // key is made when its first request is built and kept until the console
  // knows what came of it, so the same act sent again (after a lost answer)
  // carries the same key and changes nothing twice. A new act gets a new
  // key, and so does the same control sent with other content (a changed
  // draft is another request).
  const keys = React.useRef(actKeys);
  keys.current = actKeys;
  const keyOf = (act: string) => (content: Readonly<Record<string, unknown>>) => {
    const carried = JSON.stringify(content);
    const kept = keys.current.get(act);
    if (kept && kept.content === carried) return kept.key;
    const key = newKey();
    keys.current.set(act, { key, content: carried });
    return key;
  };

  /** Send a write of the act `act`, say what came of it at `at`, and read
   * the lists again: after every answer, and after no answer. */
  const send = async (at: string, act: string, write: WorkOrderWrite, params: Record<string, unknown>, orderId?: string): Promise<boolean> => {
    setBusy(at);
    setSaid((before) => { const { [at]: _gone, ...rest } = before; return rest; });
    let answer: unknown;
    try {
      answer = await api.send(write, params);
    } catch (error) {
      const refusal = workOrderRefusalOf(error);
      setBusy(null);
      // No answer at all: the write may have been made. Nothing is affirmed, and the act keeps its key.
      if (!refusal) {
        setSaid((before) => ({ ...before, [at]: { tone: "warn", text: WORK_ORDER_ANSWER_UNREADABLE } }));
        reload();
        return false;
      }
      if (workOrderRefusalSettles(refusal)) keys.current.delete(act);
      setSaid((before) => ({ ...before, [at]: { tone: "crit", text: workOrderRefusalWords(refusal, write), ...(refusal.detail ? { detail: refusal.detail } : {}) } }));
      reload();
      return false;
    }
    setBusy(null);
    const outcome = parseWorkOrderOutcome(answer);
    if (!outcome) {
      setSaid((before) => ({ ...before, [at]: { tone: "warn", text: WORK_ORDER_ANSWER_UNREADABLE } }));
      reload();
      return false;
    }
    const words = workOrderOutcomeWords(write, outcome, orderId);
    if (words.settled) keys.current.delete(act);
    setSaid((before) => ({ ...before, [at]: { tone: TONE[words.tone] ?? "neutral", text: words.text } }));
    reload();
    return words.done;
  };

  const act = (order: WorkOrderRead, side: WorkOrderSide, action: WorkOrderAction, input: { note?: string; close?: CloseDraft } = {}) => {
    const at = rowKey(order, side);
    const actId = `${at}:${action}`;
    const request = workOrderActionRequest(action, order, side, api.door, keyOf(actId), input);
    if (request.ok === false) {
      setSaid((before) => ({ ...before, [at]: { tone: "warn", text: request.why } }));
      return;
    }
    setOpened(null);
    void send(at, actId, action, request.params, order.id);
  };

  /** The operator's end of the order it read by its id. After the answer
   * the order is read by its id again, as the lists are. */
  const endAsOperator = (order: WorkOrderRead) => {
    const at = `operator:${order.id}`;
    const actId = `${at}:sever`;
    const request = workOrderOperatorSeverRequest(order, api.door, keyOf(actId));
    if (request.ok === false) {
      setSaid((before) => ({ ...before, [at]: { tone: "warn", text: request.why } }));
      return;
    }
    setOpened(null);
    void send(at, actId, "sever", request.params, order.id).then(() => readOperatorOrder(order.id));
  };

  const submitOffer = (event: React.FormEvent) => {
    event.preventDefault();
    const request = offerRequest(offer, api.door, keyOf("offer"), now());
    if (request.ok === false) {
      setOfferErrors(request.errors);
      if (request.why) setSaid((before) => ({ ...before, offer: { tone: "warn", text: request.why ?? "" } }));
      return;
    }
    setOfferErrors({});
    void send("offer", "offer", "offer", request.params).then((done) => {
      if (!done) return;
      setOffer(emptyOfferDraft());
      setUntil("");
    });
  };

  const notice = (at: string) => {
    const line = said[at];
    if (!line) return null;
    return (
      <Notice key={at} tone={line.tone} role={line.tone === "crit" ? "alert" : "status"} testId={`work-order-said:${at}`}>
        <span data-testid={`work-order-said-text:${at}`}>{line.text}</span>
        {line.detail ? (
          <TechnicalDetails summary="Details" inline={false} copyAll={false} showCount={false} testId={`work-order-said-details:${at}`}>
            <span>{line.detail}</span>
          </TechnicalDetails>
        ) : null}
      </Notice>
    );
  };

  const row = (order: WorkOrderRead, side: WorkOrderSide) => {
    const at = rowKey(order, side);
    const shown = workOrderShown(order, side, formatAbsoluteTime);
    const actions = workOrderActions(order, side, api.door);
    const none = workOrderNoActionWords(order, side, api.door);
    const withheld = workOrderWithheldWords(order, side, api.door);
    const hinted = actions.filter((offered) => offered.hint);
    const open = opened?.row === at ? opened.action : null;
    const closeProblem = closeDraftProblem(close);
    const severStep = actions.find((offered) => offered.action === "sever")?.confirm;
    return (
      <li className="work-orders__row" key={at} data-testid={`work-order:${at}`} data-mark={shown.mark}>
        <span className="work-orders__head">
          <span className="work-orders__title">{workOrderSubjectTitle(order.subject, itemTitle)}</span>
          <StatusPill tone={TONE[shown.tone] ?? "neutral"} variant="quiet" testId="work-order-state">{shown.label}</StatusPill>
        </span>
        {order.subject.kind === "proposed" && order.subject.description ? <span className="work-orders__line">{order.subject.description}</span> : null}
        {/* The other side of the order: the caller knows its own. */}
        {side === "acceptor"
          ? <PartyLine label="Offered by" party={order.offerer} memberTitle={memberTitle} />
          : <PartyLine label="Offered to" party={order.acceptor} memberTitle={memberTitle} />}
        {shown.lines.map((line, index) => <span className="work-orders__line" key={index}>{line}</span>)}
        {actions.length ? (
          <div className="cc-btn-row">
            {actions.map(({ action, label }) => (
              <Button
                key={action}
                size="sm"
                variant={action === "accept" ? "primary" : "default"}
                disabled={busy !== null}
                data-testid={`work-order-action:${at}:${action}`}
                onClick={() => {
                  if (action === "decline" || action === "close" || action === "sever") {
                    setNote("");
                    setClose({ outcome: "completed", evidence: "" });
                    setOpened({ row: at, action });
                  } else act(order, side, action);
                }}
              >
                {label}
              </Button>
            ))}
          </div>
        ) : none ? (
          <span className="work-orders__line work-orders__line--quiet" data-testid={`work-order-no-action:${at}`}>{none}</span>
        ) : null}
        {hinted.map(({ action, hint }) => (
          <span className="work-orders__line work-orders__line--quiet" key={action} data-testid={`work-order-action-hint:${at}:${action}`}>{hint}</span>
        ))}
        {withheld.map((line, index) => (
          <span className="work-orders__line work-orders__line--quiet" key={index} data-testid={`work-order-withheld:${at}`}>{line}</span>
        ))}
        {open === "decline" ? (
          <div className="work-orders__form" data-testid={`work-order-decline:${at}`}>
            <label className="work-orders__field">
              <span>A note for the offerer (optional)</span>
              <textarea value={note} onChange={(event) => setNote(event.target.value)} data-testid={`work-order-decline-note:${at}`} />
            </label>
            <div className="cc-btn-row">
              <Button size="sm" disabled={busy !== null} onClick={() => act(order, side, "decline", { note })} data-testid={`work-order-decline-send:${at}`}>Decline the offer</Button>
              <Button size="sm" variant="ghost" onClick={() => setOpened(null)}>Cancel</Button>
            </div>
          </div>
        ) : null}
        {open === "close" ? (
          <div className="work-orders__form" data-testid={`work-order-close:${at}`}>
            <label className="work-orders__field">
              <span>How the work ended</span>
              <select value={close.outcome} onChange={(event) => setClose({ ...close, outcome: event.target.value })} data-testid={`work-order-close-outcome:${at}`}>
                {CLOSE_OUTCOMES.map((outcome) => <option key={outcome.value} value={outcome.value}>{outcome.label}</option>)}
              </select>
            </label>
            <label className="work-orders__field">
              <span>Ids of the evidence recorded on the item</span>
              <textarea value={close.evidence} onChange={(event) => setClose({ ...close, evidence: event.target.value })} placeholder="One evidence id per line" data-testid={`work-order-close-evidence:${at}`} />
            </label>
            {close.outcome === "completed" ? (
              <label className="work-orders__field">
                <span>Result for the offerer (optional)</span>
                <textarea value={close.result ?? ""} onChange={(event) => setClose({ ...close, result: event.target.value })} data-testid={`work-order-close-result:${at}`} />
              </label>
            ) : null}
            {closeProblem ? <span className="work-orders__line work-orders__line--quiet" data-testid={`work-order-close-problem:${at}`}>{closeProblem}</span> : null}
            <div className="cc-btn-row">
              <Button size="sm" disabled={busy !== null || closeProblem !== null} onClick={() => act(order, side, "close", { close })} data-testid={`work-order-close-send:${at}`}>Close the work order</Button>
              <Button size="sm" variant="ghost" onClick={() => setOpened(null)}>Cancel</Button>
            </div>
          </div>
        ) : null}
        {open === "sever" && severStep ? (
          <div className="work-orders__form" data-testid={`work-order-sever:${at}`}>
            <span className="work-orders__line" data-testid={`work-order-sever-words:${at}`}>{severStep.words}</span>
            <div className="cc-btn-row">
              <Button size="sm" disabled={busy !== null} onClick={() => act(order, side, "sever")} data-testid={`work-order-sever-send:${at}`}>{severStep.label}</Button>
              <Button size="sm" variant="ghost" onClick={() => setOpened(null)}>Cancel</Button>
            </div>
          </div>
        ) : null}
        {notice(at)}
        <TechnicalId value={order.id} label="Work order" copy={false} className="work-orders__id" />
        {order.subject.kind === "item" ? <TechnicalId value={order.subject.itemId} label="Item" copy={false} className="work-orders__id" /> : null}
      </li>
    );
  };

  /** The orders a list shows: what was read of it, without the orders
   * another list shows. */
  const ordersOf = (key: string, skip: ReadonlySet<string>): WorkOrderRead[] => {
    const load = loads[key];
    return load?.kind === "page" ? load.page.orders.filter((order) => !skip.has(order.id)) : [];
  };

  const section = (key: string, title: string, side: WorkOrderSide, empty: string, skip: ReadonlySet<string> = new Set()) => {
    const load = loads[key];
    const asked = LISTS.find((list) => list.key === key)?.asked;
    const orders = ordersOf(key, skip);
    const notShown = load?.kind === "page" ? workOrdersNotShownWords(load.page) : {};
    return (
      <section className="work-orders__section" data-testid={`work-orders:${key}`} aria-label={title}>
        <h3 className="work-orders__heading">{title}</h3>
        {!load || load.kind === "reading" ? (
          <LoadingState label="Reading work orders" rows={2} testId={`work-orders-loading:${key}`} />
        ) : load.kind === "refused" ? (
          <Notice tone="warn" role="status" testId={`work-orders-refused:${key}`}>
            <span data-testid={`work-orders-refused-text:${key}`}>{workOrderReadRefusalWords(load.refusal)}</span>
            {load.refusal.detail ? (
              <TechnicalDetails summary="Details" inline={false} copyAll={false} showCount={false} testId={`work-orders-refused-details:${key}`}>
                <span>{load.refusal.detail}</span>
              </TechnicalDetails>
            ) : null}
          </Notice>
        ) : load.kind === "unreadable" ? (
          <Notice tone="warn" role="status" testId={`work-orders-unread:${key}`}>
            <span>These work orders could not be read.</span>
          </Notice>
        ) : (
          <>
            {orders.length ? <ul className="work-orders__rows">{orders.map((order) => row(order, side))}</ul> : <EmptyState inline title={empty} />}
            {notShown.unreadable ? <span className="work-orders__line work-orders__line--quiet" data-testid={`work-orders-unreadable:${key}`}>{notShown.unreadable}</span> : null}
            {notShown.repeated ? <span className="work-orders__line work-orders__line--quiet" data-testid={`work-orders-repeated:${key}`}>{notShown.repeated}</span> : null}
            {load.page.nextCursor && asked ? (
              <div className="cc-btn-row">
                <span className="work-orders__line work-orders__line--quiet">There are more than are shown here.</span>
                <Button size="sm" variant="ghost" disabled={load.more === "reading"} onClick={() => showMore(key, asked)} data-testid={`work-orders-more:${key}`}>Show more</Button>
              </div>
            ) : null}
            {load.more === "unread" ? <span className="work-orders__line work-orders__line--quiet" data-testid={`work-orders-more-unread:${key}`}>The next work orders could not be read.</span> : null}
          </>
        )}
      </section>
    );
  };

  /** The operator's form: read one order by its id, and end it where it
   * reads as an accepted order whose holder is gone. Shown only where the
   * door says the caller is an operator and the host serves the read. */
  const operatorSection = () => {
    if (!workOrderOperatorDoor(api.door) || !api.readOne || noLedger) return null;
    const load = operatorLoad;
    const order = load.kind === "order" ? load.order : null;
    const at = order ? `operator:${order.id}` : "";
    const actions = order ? workOrderOperatorActions(order, api.door) : [];
    const shown = order ? workOrderShown(order, "operator", formatAbsoluteTime) : null;
    const step = actions.find((offered) => offered.action === "sever")?.confirm;
    const open = order && opened?.row === at ? opened.action : null;
    return (
      <section className="work-orders__section" data-testid="work-orders:operator" aria-label="End a work order by its id">
        <h3 className="work-orders__heading">End a work order by its id</h3>
        <span className="work-orders__line work-orders__line--quiet">For an operator of this host: a work order you are no party of is not listed here. Enter its id to read it.</span>
        <form
          className="work-orders__form"
          data-testid="work-order-operator"
          onSubmit={(event) => {
            event.preventDefault();
            const id = workOrderIdOf(operatorId);
            if (id) readOperatorOrder(id);
          }}
        >
          <label className="work-orders__field">
            <span>Work order id</span>
            <input value={operatorId} onChange={(event) => setOperatorId(event.target.value)} data-testid="work-order-operator-id" />
          </label>
          <div className="cc-btn-row">
            <Button size="sm" type="submit" disabled={load.kind === "reading" || workOrderIdOf(operatorId) === null} data-testid="work-order-operator-read">Read the work order</Button>
          </div>
        </form>
        {load.kind === "reading" ? <LoadingState label="Reading the work order" rows={1} testId="work-order-operator-loading" /> : null}
        {load.kind === "refused" ? (
          <Notice tone="warn" role="status" testId="work-order-operator-refused">
            <span data-testid="work-order-operator-refused-text">{workOrderReadRefusalWords(load.refusal)}</span>
            {load.refusal.detail ? (
              <TechnicalDetails summary="Details" inline={false} copyAll={false} showCount={false} testId="work-order-operator-refused-details">
                <span>{load.refusal.detail}</span>
              </TechnicalDetails>
            ) : null}
          </Notice>
        ) : null}
        {load.kind === "unreadable" ? (
          <Notice tone="warn" role="status" testId="work-order-operator-unread"><span>This work order could not be read.</span></Notice>
        ) : null}
        {order && shown ? (
          <div className="work-orders__row" data-testid={`work-order:${at}`} data-mark={shown.mark}>
            <span className="work-orders__head">
              <span className="work-orders__title">{workOrderSubjectTitle(order.subject, itemTitle)}</span>
              <StatusPill tone={TONE[shown.tone] ?? "neutral"} variant="quiet" testId="work-order-state">{shown.label}</StatusPill>
            </span>
            {/* An operator is no party: both parties are shown. */}
            <PartyLine label="Offered by" party={order.offerer} memberTitle={memberTitle} />
            <PartyLine label="Offered to" party={order.acceptor} memberTitle={memberTitle} />
            {shown.lines.map((line, index) => <span className="work-orders__line" key={index}>{line}</span>)}
            {actions.length ? (
              <div className="cc-btn-row">
                {actions.map(({ action, label }) => (
                  <Button key={action} size="sm" disabled={busy !== null} data-testid={`work-order-action:${at}:${action}`} onClick={() => setOpened({ row: at, action: "sever" })}>
                    {label}
                  </Button>
                ))}
              </div>
            ) : (
              <span className="work-orders__line work-orders__line--quiet" data-testid={`work-order-no-action:${at}`}>{OPERATOR_NOTHING_TO_END}</span>
            )}
            {actions.filter((offered) => offered.hint).map(({ action, hint }) => (
              <span className="work-orders__line work-orders__line--quiet" key={action} data-testid={`work-order-action-hint:${at}:${action}`}>{hint}</span>
            ))}
            {open === "sever" && step ? (
              <div className="work-orders__form" data-testid={`work-order-sever:${at}`}>
                <span className="work-orders__line" data-testid={`work-order-sever-words:${at}`}>{step.words}</span>
                <div className="cc-btn-row">
                  <Button size="sm" disabled={busy !== null} onClick={() => endAsOperator(order)} data-testid={`work-order-sever-send:${at}`}>{step.label}</Button>
                  <Button size="sm" variant="ghost" onClick={() => setOpened(null)}>Cancel</Button>
                </div>
              </div>
            ) : null}
            <TechnicalId value={order.id} label="Work order" copy={false} className="work-orders__id" />
            {order.subject.kind === "item" ? <TechnicalId value={order.subject.itemId} label="Item" copy={false} className="work-orders__id" /> : null}
          </div>
        ) : null}
        {Object.keys(said).filter((key) => key.startsWith("operator:")).map((key) => notice(key))}
      </section>
    );
  };

  // An offer that waits for the caller is shown once, where it waits.
  const pendingLoad = loads.pending;
  // A list that was refused because there is no work ledger: there is
  // nothing to offer work in, so the panel offers no write and says the
  // read's own sentence where the offer form would be.
  let noLedger: WorkOrderRefusal | null = null;
  for (const { key } of LISTS) {
    const load = loads[key];
    if (load?.kind === "refused" && workOrdersUnavailableBy(load.refusal)) noLedger = load.refusal;
  }
  const waiting = new Set(pendingLoad?.kind === "page" ? pendingLoad.page.orders.map((order) => order.id) : []);
  // What was said of an order whose row is no longer listed stays on the
  // screen: the sentence of an answer is never lost with its row.
  const reading = LISTS.some(({ key }) => !loads[key] || loads[key].kind === "reading");
  const listed = new Set<string>([
    ...ordersOf("pending", new Set()).map((order) => rowKey(order, "acceptor")),
    ...ordersOf("offered", new Set()).map((order) => rowKey(order, "offerer")),
    ...ordersOf("taken", waiting).map((order) => rowKey(order, "acceptor")),
  ]);
  // (The offer form and the operator's form say their own answers.)
  const ownPlace = (at: string) => at === "offer" || at.startsWith("operator:");
  const unlisted = reading ? [] : Object.keys(said).filter((at) => !ownPlace(at) && !listed.has(at));
  const offerClosed = noLedger ? workOrderReadRefusalWords(noLedger) : offerClosedWords(api.door);
  const stated = offerStatedTimeWords(offer, formatAbsoluteTime);
  const field = (name: OfferField) => (offerErrors[name] ? <span className="identity-form__error" role="alert" data-testid={`work-order-offer-error:${name}`}>{offerErrors[name]}</span> : null);
  return (
    <div className="work-orders" data-testid="work-orders">
      <div className="cc-btn-row">
        <Button
          size="sm"
          variant="ghost"
          onClick={() => {
            // A person who reads again has seen what was said of the orders that are no longer listed.
            setSaid((before) => Object.fromEntries(Object.entries(before).filter(([at]) => ownPlace(at) || listed.has(at))));
            reload();
          }}
          data-testid="work-orders-reread"
        >
          Read the work orders again
        </Button>
      </div>
      {unlisted.length ? (
        <div className="work-orders__section" data-testid="work-orders-said-unlisted" aria-label="Answers about work orders that are no longer listed">
          {unlisted.map((at) => notice(at))}
        </div>
      ) : null}
      {section("pending", "Waiting for me", "acceptor", "No offer waits for your answer.")}
      {section("offered", "My orders: offered by me", "offerer", "You have offered no work.")}
      {section("taken", "My orders: offered to me", "acceptor", "No other work order was offered to you.", waiting)}
      {operatorSection()}
      <section className="work-orders__section" data-testid="work-orders:offer" aria-label="Offer work">
        <h3 className="work-orders__heading">Offer work</h3>
        {offerClosed ? (
          <Notice tone="neutral" role="status" testId="work-order-offer-closed"><span>{offerClosed}</span></Notice>
        ) : (
          <form className="work-orders__form" onSubmit={submitOffer} data-testid="work-order-offer">
            {heldItems.length ? (
              <label className="work-orders__field">
                <span>What is offered</span>
                <select value={offer.kind} onChange={(event) => setOffer({ ...offer, kind: event.target.value === "transfer" ? "transfer" : "assign" })} data-testid="work-order-offer-kind">
                  <option value="assign">New work, for the acceptor to take on</option>
                  <option value="transfer">An item I hold, handed over whole</option>
                </select>
              </label>
            ) : null}
            {offer.kind === "transfer" ? (
              <label className="work-orders__field">
                <span>Item</span>
                <select
                  value={offer.itemId}
                  onChange={(event) => {
                    const held = heldItems.find((item) => item.id === event.target.value);
                    // The item is named with the revision this form shows.
                    setOffer({ ...offer, itemId: held?.id ?? "", itemRevision: held?.revision ?? null });
                  }}
                  data-testid="work-order-offer-item"
                >
                  <option value="">Choose an item</option>
                  {heldItems.map((item) => <option key={item.id} value={item.id} title={item.id}>{item.title}</option>)}
                </select>
                {field("item")}
              </label>
            ) : (
              <>
                <label className="work-orders__field">
                  <span>Title of the work</span>
                  <input value={offer.title} onChange={(event) => setOffer({ ...offer, title: event.target.value })} data-testid="work-order-offer-title" />
                  {field("title")}
                </label>
                <label className="work-orders__field">
                  <span>Description (optional)</span>
                  <textarea value={offer.description} onChange={(event) => setOffer({ ...offer, description: event.target.value })} data-testid="work-order-offer-description" />
                </label>
              </>
            )}
            <label className="work-orders__field">
              <span>Offered to</span>
              <select value={offer.acceptor} onChange={(event) => setOffer({ ...offer, acceptor: event.target.value })} data-testid="work-order-offer-acceptor">
                <option value="">Choose a member</option>
                {members.map((member) => <option key={member.name} value={member.name} title={member.name}>{member.title}</option>)}
              </select>
              {offer.acceptor ? <TechnicalId value={offer.acceptor} label="Member" copy={false} className="work-orders__id" /> : null}
              {field("acceptor")}
            </label>
            <label className="work-orders__field">
              <span>The offer stands until (optional)</span>
              <input
                type="datetime-local"
                value={until}
                onChange={(event) => {
                  setUntil(event.target.value);
                  setOffer({ ...offer, offerExpiresAtMs: event.target.value ? new Date(event.target.value).getTime() : null });
                }}
                data-testid="work-order-offer-until"
              />
              {stated ? <span className="work-orders__line work-orders__line--quiet" data-testid="work-order-offer-stated">{stated}</span> : null}
              {field("offer_expires_at")}
            </label>
            <label className="work-orders__field">
              <span>Lease of the acceptor's claim, in seconds (optional)</span>
              <input value={offer.holderLeaseSeconds} inputMode="numeric" onChange={(event) => setOffer({ ...offer, holderLeaseSeconds: event.target.value })} data-testid="work-order-offer-lease" />
              {field("holder_lease_seconds")}
            </label>
            <label className="work-orders__field">
              <span>Note for the acceptor (optional)</span>
              <textarea value={offer.note} onChange={(event) => setOffer({ ...offer, note: event.target.value })} data-testid="work-order-offer-note" />
            </label>
            <div className="cc-btn-row">
              <Button size="sm" variant="primary" type="submit" disabled={busy !== null} data-testid="work-order-offer-send">Offer the work</Button>
            </div>
          </form>
        )}
        {notice("offer")}
      </section>
    </div>
  );
}
