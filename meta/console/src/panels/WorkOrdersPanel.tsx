import React from "react";

import { RangePager, pageRange } from "../../../packages/console-components/src/panel-kit/page-controls";
import { filterWords } from "./record-pages";
import { handoffReport, type HandoffContext } from "../lib/handoff-standing";
import { ColonyDiagnostics, type ColonyActivity } from "./ColonyDiagnostics";
import { HandoffDetail, HandoffFlag, HandoffStanding } from "./HandoffStanding";
import { useNavigationFocus } from "../lib/navigation-focus";
import { createConsoleId } from "../lib/id";
import {
  CLOSE_OUTCOMES,
  OPERATOR_NOTHING_TO_END,
  WORK_ORDER_ANSWER_UNREADABLE,
  closeDraftProblem,
  parseWorkOrderOutcome,
  workOrderActionRequest,
  workOrderActions,
  workOrderMark,
  workOrderNoActionWords,
  workOrderOperatorActions,
  workOrderOperatorDoor,
  workOrderOperatorSeverRequest,
  workOrderOutcomeWords,
  workOrderReadRefusalWords,
  workOrderRefusalOf,
  workOrderRefusalSettles,
  workOrderRefusalWords,
  workOrderShown,
  workOrderStandingLines,
  workOrderSubjectTitle,
  workOrderTermsLines,
  workOrderWithheldWords,
  workOrdersAccessDeniedBy,
  workOrdersNotShownWords,
  workOrdersUnavailableBy,
  type CloseDraft,
  type WorkOrderAction,
  type WorkOrderActionOffered,
  type WorkOrderDoor,
  type WorkOrderParty,
  type WorkOrderRead,
  type WorkOrderRefusal,
  type WorkOrderSide,
  type WorkOrderWrite,
} from "../lib/work-orders";
import {
  NO_WORK_ORDER_FILTER,
  WORK_ORDER_GROUPS,
  WORK_ORDER_GROUP_LABELS,
  listedWorkOrders,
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
  type WorkOrderGroup,
  type WorkOrderListFilter,
  type WorkOrderListKey,
  type WorkOrderListPage,
} from "../lib/work-orders-list";
import {
  createWorkOrderItemTitles,
  workOrderItemsWithoutTitle,
  type WorkOrderItemRead,
  type WorkOrderItemTitles,
} from "../lib/work-order-item-titles";
import {
  Button,
  DetailDrawer,
  DrawerLayout,
  DrawerSection,
  EmptyState,
  FilterBar,
  IconButton,
  KeyValueList,
  KitGlyph,
  ListRow,
  LoadingState,
  Notice,
  PanelHeader,
  PanelShell,
  RelativeTime,
  RowList,
  StatusPill,
  TechnicalDetails,
  formatAbsoluteTime,
  plural,
  standardPanelMenu,
  usePanelDensity,
  useShowTechnicalIds,
  type SummaryFact,
  type TechnicalDetail,
  type Tone,
} from "../../../packages/console-components/src/panel-kit";

const TONE: Record<string, Tone> = { ok: "ok", warn: "warn", crit: "crit", neutral: "neutral" };

/** The lists the panel reads. Which side the caller is on is the question
 * asked here, and nothing else says it. */
export type WorkOrdersAsked =
  /** The offers that wait for the caller's answer. */
  | { list: "pending"; side: "acceptor" }
  /** The caller's orders on one side, whatever their state. */
  | { list: "mine"; side: WorkOrderSide }
  /** Every order of the team: the gateway serves it to an operator of the
   * host, and the caller is asked about no side of them. */
  | { list: "all" };

/** What the panel needs of the gateway's order door. The panel sends
 * nothing else, and parses nothing but the answers of these. */
export interface WorkOrdersApi {
  /** What this console's door takes: a read-only console sends no write,
   * and only a door that says the caller is an operator is asked for
   * every order of the team. */
  door: WorkOrderDoor;
  /** Read one of the lists: its first page, or the page that starts at
   * `cursor` (the cursor an earlier answer of the same list gave).
   * Resolves with the gateway's answer as it is; rejects with the
   * transport's error. */
  read: (asked: WorkOrdersAsked, cursor?: string) => Promise<unknown>;
  /** Send an action. Resolves with the gateway's answer as it is; rejects
   * with the transport's error. */
  send: (write: WorkOrderWrite, params: Record<string, unknown>) => Promise<unknown>;
  /** Read one work item by its id, for an order about an item: its title
   * where the console holds none, and its description for the order's
   * detail. Resolves with the item's words, or with null where the gateway
   * answered and gave no item; rejects where no answer came. A door
   * without it is asked for no item. */
  readItem?: WorkOrderItemRead;
}

type Load =
  /** What was read of the list so far. */
  | { kind: "page"; page: WorkOrderListPage }
  | { kind: "refused"; refusal: WorkOrderRefusal }
  /** No answer, or one that is no list. */
  | { kind: "unreadable" };

type Said = { tone: Tone; text: string; detail?: string };

type Question = { key: WorkOrderListKey; asked: WorkOrdersAsked };

/** The reads of the caller's own orders, in the order they are asked. */
const OWN_LISTS: readonly Question[] = [
  { key: "pending", asked: { list: "pending", side: "acceptor" } },
  { key: "offered", asked: { list: "mine", side: "offerer" } },
  { key: "taken", asked: { list: "mine", side: "acceptor" } },
];

/** An operator's reads: its own orders, then every order of the team. */
const OPERATOR_LISTS: readonly Question[] = [...OWN_LISTS, { key: "all", asked: { list: "all" } }];

/** The actions that open a second step before anything is sent: a form,
 * or (for the end of an order, which cannot be taken back) a confirmation. */
type Stepped = "decline" | "close" | "sever";

const GROUP_TONE: Readonly<Record<WorkOrderGroup, Tone | undefined>> = { waiting: "warn", held: "ok", ended: undefined };

/** The owner key of a party, where the read carries one: a technical
 * detail, never a name. */
function ownerOf(party: WorkOrderParty): string | undefined {
  return party.kind === "local" ? party.ownerId : undefined;
}

/** Where an order's acts and answers are kept: the caller's side of it, or
 * "operator" for an order the caller is no party of. */
function placeOf(order: WorkOrderRead, viewer: WorkOrderSide | "operator"): string {
  return `${viewer}:${order.id}`;
}

/** The keys of the acts the door has not answered yet, by act, each with
 * what its request carried. They are kept outside the panel so that a
 * panel that is closed and opened again sends the same act under the same
 * key. One store is for one signed-in caller on one page: the host of the
 * panel hands in its own where callers can change without a reload. A
 * reload of the page drops the store (see lib/work-orders.ts). */
export type WorkOrderActKeys = Map<string, { key: string; content: string }>;

const PAGE_ACT_KEYS: WorkOrderActKeys = new Map();

/** The titles the panel read for itself, where its host hands in no store
 * of its own: one for the page. */
const PAGE_ITEM_TITLES: WorkOrderItemTitles = createWorkOrderItemTitles();
const ORDERS_PER_PAGE = 24;

// While a query is active, titles anywhere in the list can change its
// results. Coalesce arrivals in the same frame. Access changes still
// invalidate synchronously and never wait for the next animation frame.
function useTitleChanges(titles: WorkOrderItemTitles, searching: boolean) {
  const subscribe = React.useCallback((notify: () => void) => {
    if (!searching || typeof requestAnimationFrame === "undefined") return titles.subscribe(notify);
    let frame: number | undefined;
    let cleared = titles.clearings();
    const unsubscribe = titles.subscribe(() => {
      if (titles.clearings() !== cleared) {
        cleared = titles.clearings();
        notify();
      } else if (frame === undefined) {
        frame = requestAnimationFrame(() => { frame = undefined; notify(); });
      }
    });
    return () => {
      if (frame !== undefined) cancelAnimationFrame(frame);
      unsubscribe();
    };
  }, [titles, searching]);
  const version = searching ? titles.version : titles.clearings;
  return React.useSyncExternalStore(subscribe, version, version);
}

const noTitle = () => undefined;

type TitleOf = (id: string) => string | undefined;

// The store may finish hundreds of reads, four at a time. Subscribe to
// this row's words, without redrawing the whole panel on every answer.
function WorkOrderTitle({ order, titleOf, readTitles }: {
  order: WorkOrderRead;
  titleOf: TitleOf;
  readTitles: WorkOrderItemTitles;
}) {
  const snapshot = () => workOrderSubjectTitle(order.subject, titleOf);
  const title = React.useSyncExternalStore(readTitles.subscribe, snapshot, snapshot);
  return <span className="work-orders__title" title={title}>{title}</span>;
}

/**
 * Work orders: one list of the orders the gateway shows the caller, and
 * one order in a detail view beside it. The console offers no work: agents
 * make work orders.
 *
 * The list is the caller's own orders (the offers that wait for its answer
 * first), and, where the door says the caller is an operator of the host,
 * every order of the team. A row says what the work is, who offered it and
 * who took it, and how it stands. The detail adds the result, the terms,
 * the history, and what the caller may do: a party answers an offer made
 * to it, takes back its own, closes what it holds and ends an order whose
 * holder is gone; an operator ends an accepted order whose holder is gone,
 * though no party of it.
 *
 * Every word of an order is the model's (lib/work-orders.ts and
 * lib/work-orders-list.ts); the panel shows what a read carries and nothing
 * else, and offers an action only where the model does. A write names the
 * version of the order that was shown and the key of its act, and every
 * answer is said: an outcome, a refusal in a sentence, or that the console
 * cannot say what came of it. After every answer the lists are read again.
 */
export function WorkOrdersPanel({
  api,
  launchTeam,
  memberTitle = noTitle,
  itemTitle = noTitle,
  readTitles = PAGE_ITEM_TITLES,
  newKey = () => createConsoleId("work-order"),
  actKeys = PAGE_ACT_KEYS,
  teamControl,
  teamNote,
  handoffs,
  activity,
  now,
}: {
  api: WorkOrdersApi;
  launchTeam?: boolean;
  /** A title for an owner's id, where the console has one. */
  memberTitle?: (ownerId: string) => string | undefined;
  /** A title for an item's id, where the console has one. */
  itemTitle?: (itemId: string) => string | undefined;
  /** The titles the panel read for itself of the items the console has no
   * title for, kept for the session of the page; the page's own store
   * where none is handed in. One store is for one signed-in caller and
   * one team. */
  readTitles?: WorkOrderItemTitles;
  newKey?: () => string;
  /** The keys of the unanswered acts of this caller; the page's own store
   * where none is handed in. */
  actKeys?: WorkOrderActKeys;
  /** The control that chooses the team whose orders are shown, where the
   * console has more than one. */
  teamControl?: React.ReactNode;
  /** What the console says of the teams beside the chosen one. */
  teamNote?: string | null;
  /** Standing and work already scoped to the same team and caller as the orders. */
  handoffs?: HandoffContext;
  activity?: ColonyActivity;
  /** A fixed clock (tests, snapshots); the console's own otherwise. */
  now?: () => number;
}): React.JSX.Element {
  const [loads, setLoads] = React.useState<Partial<Record<WorkOrderListKey, Load>>>({});
  const [inFlight, setInFlight] = React.useState(0);
  const [readAtMs, setReadAtMs] = React.useState<number | undefined>(undefined);
  const [more, setMore] = React.useState<"idle" | "reading" | "unread">("idle");
  const [filter, setFilter] = React.useState<WorkOrderListFilter>(NO_WORK_ORDER_FILTER);
  const [query, setQuery] = React.useState("");
  const [filtersOpen, setFiltersOpen] = React.useState(false);
  const [page, setPage] = React.useState(0);
  const listRef = React.useRef<HTMLDivElement>(null);
  const goToPage = (index: number) => {
    setPage(index);
    const scroller = listRef.current?.parentElement;
    if (scroller) scroller.scrollTop = 0;
  };
  const clearFilters = () => {
    setQuery("");
    setFilter(NO_WORK_ORDER_FILTER);
    goToPage(0);
  };
  const [view, setView] = React.useState<"orders" | "diagnostics">("orders");
  const [selected, setSelected] = React.useState<string | null>(null);
  const [said, setSaid] = React.useState<Record<string, Said>>({});
  const [busy, setBusy] = React.useState<string | null>(null);
  const [opened, setOpened] = React.useState<{ at: string; action: Stepped; version: number } | null>(null);
  const step = React.useRef<HTMLDivElement>(null);
  const stepTrigger = React.useRef<HTMLButtonElement | null>(null);
  const restoreTrigger = React.useRef(false);
  const cancelStep = () => {
    restoreTrigger.current = true;
    setOpened(null);
  };
  React.useLayoutEffect(() => {
    if (opened) {
      // The first field, or the safe choice on an irreversible action.
      const target = step.current?.querySelector<HTMLElement>("select, textarea, [data-cancel]");
      target?.focus({ preventScroll: true });
      const drawer = step.current?.closest(".cc-drawer");
      const pinned = drawer?.hasAttribute("data-pinned-heading")
        ? drawer.querySelector(".cc-drawer__head")?.clientHeight ?? 0 : 0;
      const fits = step.current && drawer && step.current.offsetHeight + pinned + 12 <= drawer.clientHeight;
      (fits ? step.current : target?.closest("label") ?? target)?.scrollIntoView?.({ block: "nearest" });
    } else if (restoreTrigger.current) {
      restoreTrigger.current = false;
      stepTrigger.current?.focus();
    }
  }, [opened]);
  const [note, setNote] = React.useState("");
  const [close, setClose] = React.useState<CloseDraft>({ outcome: "completed", evidence: "" });
  const [density, setDensity] = usePanelDensity("work-orders");
  const [showTechnicalIds, setShowTechnicalIds] = useShowTechnicalIds("work-orders");

  // Only a door that says so in so many words is asked for every order.
  const operator = api.door?.operator === true;
  const lists = operator ? OPERATOR_LISTS : OWN_LISTS;
  const asked = React.useRef(lists);
  asked.current = lists;
  const refreshHandoffs = React.useRef(handoffs?.refresh);
  refreshHandoffs.current = handoffs?.refresh;
  const read = React.useRef(api.read);
  read.current = api.read;
  const clock = React.useRef(now ?? Date.now);
  clock.current = now ?? Date.now;
  const titles = React.useRef(readTitles);
  titles.current = readTitles;
  // The orders the caller's own lists hold, as last shown.
  const ownIds = React.useRef<ReadonlySet<string>>(new Set());
  // One read of each list at a time: an answer to an earlier question is dropped.
  const turn = React.useRef(0);
  const reload = React.useCallback(() => {
    const mine = (turn.current += 1);
    refreshHandoffs.current?.();
    const reading = asked.current;
    setInFlight(reading.length);
    setMore("idle");
    // What is shown stays shown while it is read again; a list that is asked no longer is dropped.
    setLoads((before) => Object.fromEntries(reading.flatMap(({ key }) => (before[key] ? [[key, before[key]]] : []))));
    for (const { key, asked: question } of reading) {
      const settle = (load: Load) => {
        if (turn.current !== mine) return;
        setLoads((before) => ({ ...before, [key]: load }));
        setInFlight((count) => Math.max(0, count - 1));
        setReadAtMs(clock.current());
      };
      void read.current(question).then(
        (answer) => {
          const page = parseWorkOrderListPage(answer);
          // The caller is listed every order: what is read of items from now on can be of orders of others.
          if (turn.current === mine && key === "all" && page) titles.current.markOperator();
          settle(page ? { kind: "page", page } : { kind: "unreadable" });
        },
        (error) => {
          const refusal = workOrderRefusalOf(error);
          settle(refusal ? { kind: "refused", refusal } : { kind: "unreadable" });
        },
      );
    }
  }, []);
  // Read at the mount, and again where the door's word of the caller changes: the lists asked are others then.
  React.useEffect(() => { reload(); }, [reload, operator]);

  const pageOf = React.useCallback((key: WorkOrderListKey): WorkOrderListPage | undefined => {
    const load = loads[key];
    return load?.kind === "page" ? load.page : undefined;
  }, [loads]);
  ownIds.current = React.useMemo(() => new Set(lists.flatMap(({ key }) =>
    key === "all" ? [] : (pageOf(key)?.orders ?? []).map(own => own.order.id))), [lists, pageOf]);

  // The caller is no operator of the host, as far as this panel knows:
  // the door does not say that it is one, or the gateway refused it the
  // list of every order for access, whatever the door said when the page
  // was drawn. Nothing read as an operator is kept then. The list is gone
  // with its load (its orders and its cursor with it); the detail of an
  // order that only that list held is closed and does not open again by
  // itself; and the store of the words read of work items, which says
  // itself whether it holds an operator's reads, forgets them all, so that
  // the items of the caller's own orders are read again as the caller's.
  // The mark is the store's and not this panel's: the store outlives the
  // panel (a pane closed and opened, another team chosen and back), and a
  // panel built later must not keep what an earlier one read. A store
  // without the mark drops nothing, so a refusal that is read again and
  // again reads no item twice. It follows what the panel shows, so the
  // store is cleared only once the list is off the panel: no item of an
  // order of others is asked for again in between.
  const noOperator = !operator || (loads.all?.kind === "refused" && workOrdersAccessDeniedBy(loads.all.refusal));
  React.useEffect(() => {
    if (!noOperator) return;
    readTitles.dropOperator();
    setSelected((id) => (id !== null && !ownIds.current.has(id) ? null : id));
  }, [noOperator, readTitles]);

  const withMore = lists.filter(({ key }) => pageOf(key)?.nextCursor);

  /** Read the next page of every list that has one, and add it to what is
   * shown. A next page that the gateway refuses for access is its word
   * that the caller may not read that list now: the list is then as a
   * first read that is refused so leaves it, and nothing it showed stays.
   * Any other failure of a next page says nothing of the list: what is
   * shown stays, and the page is offered again. */
  const showMore = () => {
    if (!withMore.length || more === "reading" || inFlight > 0) return;
    const mine = turn.current;
    let left = withMore.length;
    let unread = false;
    setMore("reading");
    const one = () => {
      left -= 1;
      if (left === 0) setMore(unread ? "unread" : "idle");
    };
    for (const { key, asked: question } of withMore) {
      const before = pageOf(key)!;
      void read.current(question, before.nextCursor).then(
        (answer) => {
          if (turn.current !== mine) return;
          const page = parseWorkOrderListPage(answer, before);
          if (page) setLoads((all) => ({ ...all, [key]: { kind: "page", page } }));
          else unread = true;
          one();
        },
        (error) => {
          if (turn.current !== mine) return;
          const refusal = workOrderRefusalOf(error);
          if (refusal && workOrdersAccessDeniedBy(refusal)) setLoads((all) => ({ ...all, [key]: { kind: "refused", refusal } }));
          else unread = true;
          one();
        },
      );
    }
  };

  // The key of each act that the door has not answered yet. An act is one
  // thing a person does to one order with one content: its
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
  const send = async (at: string, act: string, write: WorkOrderWrite, params: Record<string, unknown>, orderId: string): Promise<void> => {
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
        return;
      }
      if (workOrderRefusalSettles(refusal)) keys.current.delete(act);
      setSaid((before) => ({ ...before, [at]: { tone: "crit", text: workOrderRefusalWords(refusal, write), ...(refusal.detail ? { detail: refusal.detail } : {}) } }));
      reload();
      return;
    }
    setBusy(null);
    const outcome = parseWorkOrderOutcome(answer);
    if (!outcome) {
      setSaid((before) => ({ ...before, [at]: { tone: "warn", text: WORK_ORDER_ANSWER_UNREADABLE } }));
      reload();
      return;
    }
    const words = workOrderOutcomeWords(write, outcome, orderId);
    if (words.settled) keys.current.delete(act);
    setSaid((before) => ({ ...before, [at]: { tone: TONE[words.tone] ?? "neutral", text: words.text } }));
    reload();
  };

  /** A party's act on its own order. */
  const act = (order: WorkOrderRead, side: WorkOrderSide, action: WorkOrderAction, input: { note?: string; close?: CloseDraft } = {}) => {
    const at = placeOf(order, side);
    const actId = `${at}:${action}`;
    const request = workOrderActionRequest(action, order, side, api.door, keyOf(actId), input);
    if (request.ok === false) {
      setSaid((before) => ({ ...before, [at]: { tone: "warn", text: request.why } }));
      return;
    }
    setOpened(null);
    void send(at, actId, action, request.params, order.id);
  };

  /** An operator's end of an order it is no party of. */
  const endAsOperator = (order: WorkOrderRead) => {
    const at = placeOf(order, "operator");
    const actId = `${at}:sever`;
    const request = workOrderOperatorSeverRequest(order, api.door, keyOf(actId));
    if (request.ok === false) {
      setSaid((before) => ({ ...before, [at]: { tone: "warn", text: request.why } }));
      return;
    }
    setOpened(null);
    void send(at, actId, "sever", request.params, order.id);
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

  // ── What is listed ──────────────────────────────────────────────────
  const firstLoad = lists.some(({ key }) => !loads[key]);
  const refreshing = inFlight > 0;
  const orders = React.useMemo(() => listedWorkOrders(
    Object.fromEntries(lists.map(({ key }) => [key, pageOf(key)])),
  ), [lists, pageOf]);
  const report = React.useMemo(() => handoffs ? handoffReport(orders, handoffs, memberTitle) : undefined,
    [orders, handoffs, memberTitle]);
  const anyPage = lists.some(({ key }) => loads[key]?.kind === "page");
  // The gateway answered the list of every order: the caller's own orders are a part of what is listed.
  const everyOrderListed = operator && loads.all?.kind === "page";
  const failures = lists.flatMap(({ key }) => {
    const load = loads[key];
    if (!load || load.kind === "page") return [];
    // The list of every order is refused so to a caller that is no operator
    // at the door that was asked: the caller's own orders are the list.
    if (key === "all" && load.kind === "refused" && workOrdersAccessDeniedBy(load.refusal)) return [];
    return [load.kind === "refused" ? load.refusal : null];
  });
  const refusal = failures.find((failure): failure is WorkOrderRefusal => failure !== null) ?? null;
  const failureWords = refusal ? workOrderReadRefusalWords(refusal) : "These work orders could not be read.";
  // A read that was refused because there is no work ledger: there are no work orders to list.
  const noLedger = failures.find((failure): failure is WorkOrderRefusal => failure !== null && workOrdersUnavailableBy(failure)) ?? null;
  const titleOf = React.useCallback((id: string) =>
    itemTitle(id) ?? readTitles.titleOf(id) ?? undefined, [itemTitle, readTitles]);
  const searching = Boolean(query.trim());
  // Search all loaded orders, including titles arriving after typing.
  // Never search the unshown descriptions or the contents of a result.
  const titleVersion = useTitleChanges(readTitles, searching || view === "diagnostics");
  const searchFields = React.useMemo(() => {
    if (!searching) return null;
    return new Map(orders.map(listed => {
      const { order } = listed;
      const group = workOrderGroup(order);
      return [order.id, [
        workOrderPartiesWords(listed, memberTitle),
        workOrderWaitsForCaller(listed) ? "Needs your answer" : workOrderShown(order, workOrderViewerOf(listed), formatAbsoluteTime).label,
        group && WORK_ORDER_GROUP_LABELS[group], order.id, order.subject.kind === "item" ? order.subject.itemId : "",
      ].join(" ")];
    }));
  }, [orders, memberTitle, searching]);
  const matches = React.useMemo(() => filterWords(orders, query, ({ order }) =>
    `${workOrderSubjectTitle(order.subject, titleOf)} ${searchFields?.get(order.id)}`),
  [orders, query, titleOf, searchFields, titleVersion]);
  const shownBy = React.useMemo<WorkOrderListFilter>(() =>
    ({ groups: filter.groups, mine: filter.mine && everyOrderListed }), [filter, everyOrderListed]);
  const shownOrders = React.useMemo(() => workOrdersShownBy(matches, shownBy), [matches, shownBy]);
  const counts = React.useMemo(() => workOrderFilterCounts(matches, shownBy), [matches, shownBy]);
  const figures = React.useMemo(() => workOrderListFigures(orders), [orders]);
  const hasSearch = orders.length > 8 || Boolean(query) || withMore.length > 0;
  const filterCount = shownBy.groups.length + Number(shownBy.mine);
  const range = pageRange(shownOrders.length, ORDERS_PER_PAGE, page);
  const visible = shownOrders.slice(range.start, range.end);
  const notShown = lists.reduce(
    (sum, { key }) => ({ unreadable: sum.unreadable + (pageOf(key)?.unreadable ?? 0), repeated: sum.repeated + (pageOf(key)?.repeated ?? 0) }),
    { unreadable: 0, repeated: 0 },
  );
  const notShownWords = workOrdersNotShownWords(notShown);
  const partial = refreshing || failures.length > 0 || withMore.length > 0 || more !== "idle" ||
    notShown.unreadable > 0 || notShown.repeated > 0;
  const open = selected ? orders.find((listed) => listed.order.id === selected) ?? null : null;
  const locked = busy !== null || refreshing;

  // ── The words of the orders' items ──────────────────────────────────
  // An order about a work item is named by the item's title: the
  // console's own title of it first. For an item the console has no title
  // for (it holds the items of its WorkGraph read, which a page that never
  // showed WorkGraph has not made, and which holds no item of another team
  // and, unless a person shows finished items there, no finished one) the
  // panel asks the gateway for that one
  // item, once in the session of the page, and names the order by a
  // neutral word until the answer is there.
  //
  // The items of every listed order are asked for, right behind a read of
  // the lists, whatever the filter shows: so nothing is sent when a filter
  // is changed or a detail is opened on a team whose items the console
  // does not hold, and a team that went to sleep while its orders are shown
  // is woken by no such act. The item of the order whose detail is open is
  // asked for too, for its description: it is one more read only where the
  // console holds that item's title, which it does of no sleeping team.
  const openSubject = open?.order.subject;
  const openItem = openSubject?.kind === "item" ? openSubject.itemId : undefined;
  const openTitle = () => openSubject ? workOrderSubjectTitle(openSubject, titleOf) : "";
  const openDescription = () => openItem ? readTitles.descriptionOf(openItem) : undefined;
  const detailTitle = React.useSyncExternalStore(readTitles.subscribe, openTitle, openTitle);
  const description = React.useSyncExternalStore(readTitles.subscribe, openDescription, openDescription);
  const untitled = React.useMemo(() => workOrderItemsWithoutTitle(orders.map(listed => listed.order), itemTitle),
    [orders, itemTitle]);
  const wanted = React.useMemo(() =>
    openItem && !untitled.includes(openItem) ? [...untitled, openItem] : untitled, [openItem, untitled]);
  const toRead = React.useRef(wanted);
  toRead.current = wanted;
  const readItem = React.useRef(api.readItem);
  readItem.current = api.readItem;
  const wantedKey = React.useMemo(() => JSON.stringify(wanted), [wanted]);
  // Whether this panel holds the list of every order: its reads of items can then be of orders of others.
  const holdsEvery = React.useRef(everyOrderListed);
  holdsEvery.current = everyOrderListed;
  // The store was cleared (the caller is an operator no more): the items of the orders that are still listed
  // are read again, right behind the read of the lists that told so. It is a count of the clearings and not
  // of the reads that ended: a read that failed is not made again before the next read of the lists.
  const clearings = readTitles.clearings();
  React.useEffect(() => {
    const read = readItem.current;
    // Asked once the lists are read. A read that got no answer keeps
    // nothing, and is made again after the next read of the lists.
    if (!read || refreshing || toRead.current.length === 0) return;
    if (holdsEvery.current) readTitles.markOperator();
    readTitles.read(toRead.current, read);
  }, [readTitles, refreshing, wantedKey, clearings]);

  // What was said of an order that is no longer listed stays on the
  // screen: the sentence of an answer is never lost with its row.
  const listedPlaces = React.useMemo(() => new Set(orders.flatMap(listed =>
    (listed.sides.length ? listed.sides : (["operator"] as const)).map(viewer => placeOf(listed.order, viewer)))),
  [orders]);
  const unlisted = firstLoad || refreshing ? [] : Object.keys(said).filter((at) => !listedPlaces.has(at));

  const reread = () => {
    // A person who reads again has seen what was said of the orders that are no longer listed.
    setSaid((before) => Object.fromEntries(Object.entries(before).filter(([at]) => listedPlaces.has(at))));
    reload();
  };

  const select = (orderId: string | null) => {
    setView("orders");
    setSelected(orderId);
    setOpened(null);
  };

  // File links belong to the launch team. Search only the same lists the
  // caller can already read and never interrupt an action in progress.
  useNavigationFocus("work-order", id => {
    if (!launchTeam || busy || opened) return;
    clearFilters();
    setQuery(id);
    select(id);
  });

  // ── One order's actions ─────────────────────────────────────────────
  /** What the caller may do to an order at one place, with the second step
   * of an action that has one, and what was said of the last act there. */
  const actionsAt = (
    order: WorkOrderRead,
    at: string,
    offered: readonly WorkOrderActionOffered[],
    words: { none: string | null; withheld: readonly string[] },
    sendAction: (action: WorkOrderAction, input?: { note?: string; close?: CloseDraft }) => void,
  ) => {
    const answer = notice(at);
    if (!offered.length && !words.none && !words.withheld.length && !answer) return null;
    const openHere = opened?.at === at && offered.some(entry => entry.action === opened.action) ? opened.action : null;
    const changed = Boolean(openHere && opened && opened.version !== order.version);
    const stepProps = {
      ref: step,
      className: "work-orders__form",
      onKeyDown: (event: React.KeyboardEvent) => {
        if (event.key !== "Escape" || event.defaultPrevented || event.nativeEvent.isComposing || event.keyCode === 229) return;
        event.preventDefault();
        event.stopPropagation();
        cancelStep();
      },
    };
    const cancel = <Button size="sm" variant="ghost" data-cancel onClick={cancelStep}>Cancel</Button>;
    const closeProblem = closeDraftProblem(close);
    const severStep = offered.find((entry) => entry.action === "sever")?.confirm;
    return (
      <div className="work-orders__actions" key={at} data-testid={`work-order-actions:${at}`}>
        {offered.length ? (
          <div className="cc-btn-row">
            {offered.map(({ action, label }) => (
              <Button
                key={action}
                size="sm"
                variant={action === "accept" ? "primary" : "default"}
                disabled={locked || Boolean(openHere)}
                aria-expanded={action === "accept" || action === "withdraw" ? undefined : openHere === action}
                data-testid={`work-order-action:${at}:${action}`}
                onClick={event => {
                  if (action === "decline" || action === "close" || action === "sever") {
                    setNote("");
                    setClose({ outcome: "completed", evidence: "" });
                    stepTrigger.current = event.currentTarget;
                    setOpened({ at, action, version: order.version });
                  } else sendAction(action);
                }}
              >
                {label}
              </Button>
            ))}
          </div>
        ) : words.none ? (
          <p className="work-orders__note" data-testid={`work-order-no-action:${at}`}>{words.none}</p>
        ) : null}
        {offered.filter((entry) => entry.hint).map(({ action, hint }) => (
          <p className="work-orders__note" key={action} data-testid={`work-order-action-hint:${at}:${action}`}>{hint}</p>
        ))}
        {words.withheld.map((line, index) => (
          <p className="work-orders__note" key={index} data-testid={`work-order-withheld:${at}`}>{line}</p>
        ))}
        {changed && opened ? (
          <Notice tone="warn" role="status" testId="work-orders-version-changed"
            action={<Button size="sm" disabled={locked} onClick={() => setOpened({ ...opened, version: order.version })}>
              Keep draft for this version
            </Button>}
          >
            The order changed. Review the current details before continuing.
          </Notice>
        ) : null}
        {openHere === "decline" ? (
          <div {...stepProps} data-testid={`work-order-decline:${at}`}>
            <label className="work-orders__field">
              <span>A note for the offerer (optional)</span>
              <textarea className="cc-input" value={note} onChange={(event) => setNote(event.target.value)} data-testid={`work-order-decline-note:${at}`} />
            </label>
            <div className="cc-btn-row">
              <Button size="sm" variant="danger" disabled={locked || changed} onClick={() => sendAction("decline", { note })} data-testid={`work-order-decline-send:${at}`}>Decline the offer</Button>
              {cancel}
            </div>
          </div>
        ) : null}
        {openHere === "close" ? (
          <div {...stepProps} data-testid={`work-order-close:${at}`}>
            <label className="work-orders__field">
              <span>How the work ended</span>
              <select className="cc-input" value={close.outcome} onChange={(event) => setClose({ ...close, outcome: event.target.value })} data-testid={`work-order-close-outcome:${at}`}>
                {CLOSE_OUTCOMES.map((outcome) => <option key={outcome.value} value={outcome.value}>{outcome.label}</option>)}
              </select>
            </label>
            <label className="work-orders__field">
              <span>Evidence IDs recorded on the item</span>
              <textarea className="cc-input" value={close.evidence} onChange={(event) => setClose({ ...close, evidence: event.target.value })} placeholder="One evidence ID per line" data-testid={`work-order-close-evidence:${at}`} />
            </label>
            {close.outcome === "completed" ? (
              <label className="work-orders__field">
                <span>Result for the offerer (optional)</span>
                <textarea className="cc-input" value={close.result ?? ""} onChange={(event) => setClose({ ...close, result: event.target.value })} data-testid={`work-order-close-result:${at}`} />
              </label>
            ) : null}
            {closeProblem ? <p className="work-orders__note" data-testid={`work-order-close-problem:${at}`}>{closeProblem}</p> : null}
            <div className="cc-btn-row">
              <Button size="sm" variant="primary" disabled={locked || changed || closeProblem !== null} onClick={() => sendAction("close", { close })} data-testid={`work-order-close-send:${at}`}>Close the work order</Button>
              {cancel}
            </div>
          </div>
        ) : null}
        {openHere === "sever" && severStep ? (
          <div {...stepProps} data-testid={`work-order-sever:${at}`}>
            <p className="work-orders__text" data-testid={`work-order-sever-words:${at}`}>{severStep.words}</p>
            <div className="cc-btn-row">
              <Button size="sm" variant="danger" disabled={locked || changed} onClick={() => sendAction("sever")} data-testid={`work-order-sever-send:${at}`}>{severStep.label}</Button>
              {cancel}
            </div>
          </div>
        ) : null}
        {answer}
      </div>
    );
  };

  /** The actions of an order: a party's on each side the caller asked
   * about, and an operator's on an order the caller is no party of. */
  const actionsOf = (listed: ListedWorkOrder) => {
    const { order } = listed;
    if (listed.sides.length) {
      return listed.sides.map((side) => actionsAt(
        order,
        placeOf(order, side),
        workOrderActions(order, side, api.door),
        { none: workOrderNoActionWords(order, side, api.door), withheld: workOrderWithheldWords(order, side, api.door) },
        (action, input) => act(order, side, action, input),
      ));
    }
    const offered = workOrderOperatorActions(order, api.door);
    const mark = workOrderMark(order);
    // An accepted order an operator cannot end says why; an order in another state has nothing to end.
    const none = !offered.length && workOrderOperatorDoor(api.door) && (mark === "accepted" || mark === "stale_accepted") ? OPERATOR_NOTHING_TO_END : null;
    return [actionsAt(order, placeOf(order, "operator"), offered, { none, withheld: [] }, () => endAsOperator(order))];
  };

  // ── One order in the detail view ────────────────────────────────────
  const detailOf = (listed: ListedWorkOrder) => {
    const { order } = listed;
    const viewer = workOrderViewerOf(listed);
    const shown = workOrderShown(order, viewer, formatAbsoluteTime);
    const standing = workOrderStandingLines(order, viewer, formatAbsoluteTime);
    const terms = workOrderTermsLines(order, formatAbsoluteTime);
    const history = workOrderHistory(listed, memberTitle);
    const taken = workOrderTaken(listed);
    const handoff = report?.rows.get(order.id);
    const result = order.closure?.result;
    // What the work is, as it was described: the offer's own description
    // of new work, or the description of the item the order is about,
    // where the panel read that item.
    const work = order.subject.kind === "proposed"
      ? order.subject.description
      : order.subject.kind === "item" ? description ?? undefined : undefined;
    const actions = actionsOf(listed).filter(Boolean);
    const technical: Array<TechnicalDetail | null> = [
      { label: "Work order", value: order.id },
      order.subject.kind === "item" ? { label: "Item", value: order.subject.itemId } : null,
      ownerOf(order.offerer) ? { label: "Offerer", value: ownerOf(order.offerer) } : null,
      ownerOf(order.acceptor) ? { label: "Acceptor", value: ownerOf(order.acceptor) } : null,
      { label: "Version", value: order.version },
      order.createdAtMs !== undefined ? { label: "Offered", value: formatAbsoluteTime(order.createdAtMs), plain: true } : null,
      order.updatedAtMs !== undefined ? { label: "Last change", value: formatAbsoluteTime(order.updatedAtMs), plain: true } : null,
    ];
    return (
      <DetailDrawer
        key={order.id}
        title={detailTitle}
        status={<StatusPill tone={TONE[shown.tone] ?? "neutral"} testId="work-order-detail-state">{shown.label}</StatusPill>}
        subtitle={<span data-testid="work-order-detail-parties">{workOrderPartiesWords(listed, memberTitle)}</span>}
        onClose={() => select(null)}
        testId={`work-order-detail:${order.id}`}
        closeTestId="work-order-detail-close"
        actions={actions.length ? <div className="work-orders__blocks">{actions}</div> : undefined}
        technical={technical}
      >
        <DrawerSection label="Who" testId="work-order-detail-who">
          <KeyValueList
            items={[
              { label: "Offered by", value: workOrderPartyName(order.offerer, memberTitle), testId: "work-order-detail-offerer" },
              { label: taken ? "Taken by" : "Offered to", value: workOrderPartyName(order.acceptor, memberTitle), testId: "work-order-detail-acceptor" },
            ]}
          />
        </DrawerSection>
        {handoff ? <HandoffDetail row={handoff} capturedAt={report?.capturedAt} /> : null}
        <DrawerSection label="How it stands" testId="work-order-detail-standing">
          {standing.map((line, index) => <p className="work-orders__text" key={index}>{line}</p>)}
        </DrawerSection>
        {result ? (
          <DrawerSection label="Result" testId="work-order-detail-result">
            <blockquote className="work-orders__quote">{result}</blockquote>
            <p className="work-orders__note">In the words of whoever held the work. It is their report, not a check of it.</p>
          </DrawerSection>
        ) : null}
        {work ? (
          <DrawerSection label="The work" testId="work-order-detail-work">
            <p className="work-orders__text">{work}</p>
          </DrawerSection>
        ) : null}
        {terms.length ? (
          <DrawerSection label="Terms of the offer" testId="work-order-detail-terms">
            {terms.map((line, index) => <p className="work-orders__text" key={index}>{line}</p>)}
          </DrawerSection>
        ) : null}
        {history.length ? (
          <DrawerSection label="History" count={history.length} testId="work-order-detail-history">
            <ol className="work-orders__history">
              {history.map((step, index) => (
                <li key={index} data-testid="work-order-step">
                  <span className="work-orders__step">{step.text}</span>
                  {step.atMs !== undefined ? <time className="work-orders__when" dateTime={new Date(step.atMs).toISOString()}>{formatAbsoluteTime(step.atMs)}</time> : null}
                  {step.reason ? <span className="work-orders__note">{step.reason}</span> : null}
                  {step.note ? <blockquote className="work-orders__quote">{step.note}</blockquote> : null}
                </li>
              ))}
            </ol>
          </DrawerSection>
        ) : null}
      </DetailDrawer>
    );
  };

  // ── One order in the list ───────────────────────────────────────────
  const row = (listed: ListedWorkOrder) => {
    const { order } = listed;
    const viewer = workOrderViewerOf(listed);
    const shown = workOrderShown(order, viewer, formatAbsoluteTime);
    const changed = workOrderLastChangeMs(order);
    const waits = workOrderWaitsForCaller(listed);
    const handoff = report?.rows.get(order.id);
    return (
      <ListRow
        key={order.id}
        testId={`work-order:${placeOf(order, viewer)}`}
        title={<WorkOrderTitle order={order} titleOf={titleOf} readTitles={readTitles} />}
        subtitle={<span data-testid="work-order-parties">{workOrderPartiesWords(listed, memberTitle)}</span>}
        meta={(
          <>
            {waits
              ? <StatusPill tone="warn" testId="work-order-needs-answer">Needs your answer</StatusPill>
              : <StatusPill tone={TONE[shown.tone] ?? "neutral"} variant="quiet" testId="work-order-state">{shown.label}</StatusPill>}
            {handoff ? <HandoffFlag row={handoff} /> : null}
            {changed !== undefined ? <RelativeTime value={changed} now={now?.()} /> : null}
          </>
        )}
        onActivate={() => select(selected === order.id ? null : order.id)}
        selected={selected === order.id}
        dataAttributes={{ "data-mark": shown.mark }}
      />
    );
  };

  // ── The panel ───────────────────────────────────────────────────────
  const summary: Array<SummaryFact | null> = firstLoad
    ? [{ key: "loading", text: "Loading work orders", announce: false }]
    : anyPage
      ? [
          { key: "total", text: figures.total, testId: "work-orders-total" },
          figures.waitingForCaller ? { key: "waiting", text: figures.waitingForCaller, tone: "warn", testId: "work-orders-waiting-for-you" } : null,
        ]
      : [];
  const diagnostics = Boolean(handoffs && anyPage && !firstLoad && view === "diagnostics");
  const header = (
    <PanelHeader
      title="Work orders"
      summary={summary}
      summaryTestId="work-orders-summary"
      freshness={anyPage ? { at: readAtMs, updating: refreshing, testId: "work-orders-freshness" } : undefined}
      refreshing={refreshing && !firstLoad}
      actions={teamControl}
      view={handoffs && anyPage && !firstLoad ? {
        ariaLabel: "Work orders view", value: view,
        onChange: setView,
        options: [
          { id: "orders", label: "Orders", glyph: "list" },
          { id: "diagnostics", label: "Diagnostics", glyph: "graph", disabled: !!opened || busy !== null },
        ],
      } : undefined}
      tools={<IconButton label="Read the work orders again" glyph="refresh" busy={refreshing} onClick={reread} data-testid="work-orders-reread" />}
      menu={{
        label: "More actions for Work orders",
        triggerTestId: "work-orders-menu",
        items: standardPanelMenu({
          density,
          onDensityChange: setDensity,
          showTechnicalIds,
          onShowTechnicalIdsChange: setShowTechnicalIds,
          getCopyData: () => ({ orders: orders.map((listed) => ({ ...listed.order, sides: listed.sides })) }),
          onRefresh: reread,
          refreshing,
          testIdPrefix: "work-orders",
        }),
      }}
    />
  );

  let body: React.ReactNode;
  if (diagnostics && handoffs && report) {
    body = (
      <ColonyDiagnostics context={handoffs} report={report} activity={activity} now={clock.current()}
        orders={orders} titleOf={titleOf} memberTitle={memberTitle} onReview={locked ? undefined : select} />
    );
  } else if (firstLoad) {
    body = <LoadingState label="Loading work orders" rows={4} testId="work-orders-loading" />;
  } else if (!anyPage && noLedger) {
    body = (
      <EmptyState
        kind="not-configured"
        illustration="not-configured"
        role="status"
        title="This team keeps no work orders"
        body={<span data-testid="work-orders-refused-text">{workOrderReadRefusalWords(noLedger)}</span>}
        testId="work-orders-unavailable"
      />
    );
  } else if (!anyPage) {
    body = (
      <EmptyState
        kind="error"
        illustration="error"
        role="status"
        title="Couldn't load work orders"
        body={<span data-testid="work-orders-refused-text">{failureWords}</span>}
        action={<Button size="sm" onClick={reread} data-testid="work-orders-retry">Retry</Button>}
        details={refusal?.detail ? [{ label: "Error", value: refusal.detail, plain: true }] : undefined}
        testId="work-orders-error"
      />
    );
  } else if (handoffs && partial && orders.length === 0) {
    body = (
      <EmptyState
        illustration="work"
        title="No orders in the available results"
        body="The order list is incomplete. Other handoffs are unknown."
        testId="work-orders-empty"
        action={withMore.length ? (
          <Button size="sm" disabled={more === "reading" || refreshing} onClick={showMore} data-testid="work-orders-more">
            Load more
          </Button>
        ) : undefined}
      />
    );
  } else if (orders.length === 0) {
    body = (
      <EmptyState
        illustration="work"
        title="No work orders yet"
        body={everyOrderListed
          ? "Agents offer work to each other, and to people, with work orders. None has been made in this team."
          : "Agents offer work to each other, and to people, with work orders. None involves you: an offer made to you is listed here for your answer."}
        testId="work-orders-empty"
      />
    );
  } else {
    const main = (
      <div className="work-orders__main" ref={listRef}>
        {withMore.length ? (
          <div className="work-orders__more" data-testid="work-orders-more-row">
            <span className="work-orders__note">
              {searching ? "Search covers loaded orders only." : "There are more than are shown here."}
            </span>
            <Button size="sm" disabled={more === "reading" || refreshing} onClick={showMore} data-testid="work-orders-more">
              {more === "reading" ? "Loading…" : "Load more"}
            </Button>
          </div>
        ) : null}
        {more === "unread" ? <p className="work-orders__note work-orders__foot" role="status" data-testid="work-orders-more-unread">The next work orders could not be read.</p> : null}
        {shownOrders.length ? (
          <RowList className="work-orders__rows" testId="work-orders-rows">{visible.map(row)}</RowList>
        ) : (
          <EmptyState
            kind="filtered"
            illustration="search"
            title={searching ? (withMore.length ? "No matches in loaded orders" : "No matching work orders") : workOrdersNoneShownWords(shownBy)}
            action={<Button size="sm" onClick={clearFilters} data-testid="work-orders-filter-clear">Clear filters</Button>}
            testId="work-orders-none"
          />
        )}
        {notShownWords.unreadable ? <p className="work-orders__note work-orders__foot" data-testid="work-orders-unreadable">{notShownWords.unreadable}</p> : null}
        {notShownWords.repeated ? <p className="work-orders__note work-orders__foot" data-testid="work-orders-repeated">{notShownWords.repeated}</p> : null}
      </div>
    );
    body = (
      <DrawerLayout
        main={main}
        drawer={open ? detailOf(open) : undefined}
        open={Boolean(open)}
        onClose={() => select(null)}
        persistKey="work-orders"
        backLabel="All work orders"
        backTestId="work-orders-detail-back"
        testId="work-orders-layout"
      />
    );
  }

  return (
    <PanelShell className="work-orders-panel" testId="work-orders-panel" density={density} showTechnicalIds={showTechnicalIds}>
      {header}
      {teamNote ? <p className="work-orders__note work-orders__band" data-testid="work-orders-team-note">{teamNote}</p> : null}
      {handoffs && report && !firstLoad ? (
        <HandoffStanding context={handoffs} report={report} orders={orders} partial={partial}
          selected={diagnostics ? null : selected} onReview={locked || opened ? undefined : select} refreshing={refreshing}
          scope={!anyPage ? "unavailable" : everyOrderListed ? "all" : "own"} />
      ) : null}
      {!diagnostics && anyPage && orders.length > 0 ? (
        <FilterBar
          className={filtersOpen ? "work-orders__filters is-expanded" : "work-orders__filters"}
          testId="work-orders-filters"
          ariaLabel="Filter work orders"
          afterSearch={hasSearch ? (
            <Button
              className="work-orders__refine" size="sm" aria-expanded={filtersOpen}
              data-testid="work-orders-refine" onClick={() => setFiltersOpen(value => !value)}
            >
              <KitGlyph name="filter" /> Filters
              {filterCount ? <span className="cc-count">{filterCount}</span> : null}
            </Button>
          ) : null}
          search={hasSearch ? {
            label: "Search work orders", placeholder: withMore.length ? "Search loaded orders" : "Search work orders", value: query, testId: "work-orders-search",
            onChange: value => { setQuery(value); goToPage(0); },
          } : undefined}
          chips={[
            ...WORK_ORDER_GROUPS.map((group) => ({
              key: group,
              label: WORK_ORDER_GROUP_LABELS[group],
              count: counts[group],
              tone: GROUP_TONE[group],
              pressed: filter.groups.includes(group),
              onToggle: (pressed: boolean) => {
                goToPage(0);
                setFilter(before => ({
                  ...before,
                  groups: pressed ? [...before.groups, group] : before.groups.filter(kept => kept !== group),
                }));
              },
              testId: `work-orders-filter:${group}`,
            })),
            // Only where every order of the team is listed are the caller's own a part of the list.
            ...(everyOrderListed ? [{
              key: "mine",
              label: "Mine",
              count: counts.mine,
              pressed: filter.mine,
              onToggle: (pressed: boolean) => { goToPage(0); setFilter(before => ({ ...before, mine: pressed })); },
              testId: "work-orders-filter:mine",
            }] : []),
          ]}
          modified={shownBy.groups.length > 0 || shownBy.mine}
          onClear={clearFilters}
        >
          {range.total > 1
            ? <RangePager range={range} label="work orders" onChange={goToPage} />
            : searching ? <span className="record-pages__count" role="status">{plural(shownOrders.length, "match", "matches")}</span> : null}
        </FilterBar>
      ) : null}
      <div className="work-orders" data-testid="work-orders" aria-busy={refreshing}>
        {anyPage && failures.length ? (
          <Notice
            tone="warn"
            role="status"
            className="work-orders__band"
            testId="work-orders-partial"
            action={<Button size="sm" onClick={reread} data-testid="work-orders-retry">Read again</Button>}
          >
            <span data-testid="work-orders-partial-text">Some work orders could not be read, so this list may be incomplete. {failureWords}</span>
          </Notice>
        ) : null}
        {unlisted.length ? (
          <div className="work-orders__band" data-testid="work-orders-said-unlisted" aria-label="Answers about work orders that are no longer listed">
            {unlisted.map((at) => notice(at))}
          </div>
        ) : null}
        {body}
      </div>
    </PanelShell>
  );
}
