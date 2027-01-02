import { jsonRpcErrorCode } from "./errors";
import type {
  WorkGraphEventsResult,
  WorkGraphSnapshotResult,
  WorkGraphWireBinding,
  WorkGraphWireEdge,
  WorkGraphWireEvent,
  WorkGraphWireItem,
} from "../types";

/// What the WorkGraph panel reads of the ledger.
///
/// By default the working set alone: the snapshot's own default leaves
/// finished rows out, so the panel asks for the open, in progress and blocked
/// items and is sent no finished one. How many items finished, and how many
/// of those failed, is asked of the runtime in two reads that return no item,
/// and only when the working set gained or lost an item (or a person
/// refreshed): every snapshot call costs the runtime a pass over the ledger.
///
/// Once a person asks for finished items: a window of every status, most
/// recently updated first. When that window is cut it drops the items updated
/// longest ago, which are the open ones nobody touched, so the working set is
/// then read on its own and joined in.
///
/// An item a person has open is kept among the items whatever its status:
/// when a read does not hold it, that one item is read by its id.
///
/// The ledger's events are not read with the items: they are read when a
/// person asks for the activity (`readWorkGraphActivity`).
///
/// The runtime shapes every answer for its caller; this only joins what it
/// answered.

export interface WorkGraphLedgerRead {
  items: WorkGraphWireItem[];
  edges: WorkGraphWireEdge[];
  attention: WorkGraphWireBinding[];
  /// The runtime's ready ids; null when it sends none (the panel derives
  /// readiness itself).
  readyItemIds: string[] | null;
  /// Read by id or retained after a failed refresh, without snapshot readiness.
  outsideSnapshotIds?: string[];
  operational?: boolean;
  supportsDisposition?: boolean;
  supportsWaitNote?: boolean;
  capturedAt: string | null;
  eventHighWaterMark: number | null | undefined;
  /// The read was cut. With finished rows held: the page of every status was
  /// cut, so finished items beyond it are not held. Without: the working set
  /// did not fit one read.
  truncated: boolean;
  /// Items of every status the runtime holds for this reader; null when it
  /// does not say, and when only the working set was read.
  total: number | null;
  /// Unfinished items the runtime holds; known when they were read on their
  /// own and the runtime says, or when the first page was the whole ledger.
  liveTotal: number | null;
  /// Every unfinished item is held.
  liveComplete: boolean;
  /// The items include finished ones: a person asked for them. False: the
  /// working set alone was read.
  finishedHeld: boolean;
  /// Scope of this read. Never join rows or counts from another namespace.
  scope?: Pick<WorkGraphSnapshotResult, "realm_id" | "namespace" | "all_namespaces">;
  /// Another page can be requested from this gateway.
  more?: boolean;
  /// The ledger changed or a continuation could not be verified.
  moved?: boolean;
}

// Read-only finished rows from an authorized History prefix. They never
// enter the held ledger, cursor memory, or any action or activity view.
export type HistoryPreview = Pick<WorkGraphLedgerRead, "items" | "capturedAt">;

export type WorkGraphSnapshotReader = (
  params: { include_terminal?: boolean; limit: number; statuses?: string[]; cursor?: string },
) => Promise<WorkGraphSnapshotResult | null>;

const FINISHED = new Set<string>(["completed", "cancelled", "failed"]);

function cutOf(snapshot: WorkGraphSnapshotResult | null, limit: number): boolean {
  // The runtime's own word decides; one that predates the field leaves a
  // full page as a page that may have more behind it.
  if (typeof snapshot?.truncated === "boolean") return snapshot.truncated;
  return (snapshot?.items?.length ?? 0) >= limit;
}

/** Ordinary refreshes cover two pages per scope. The operator can
 * extend the window. If readiness changes while reading, the same
 * window can be retried once from a fresh first page. */
export const WORKGRAPH_INITIAL_PAGES = 2;

interface SnapshotPrefix {
  /** Raw window before mixing in an open drawer or a different status query. */
  result: WorkGraphSnapshotResult;
  visited: ReadonlySet<string>;
}

interface SnapshotWindow {
  result: WorkGraphSnapshotResult | null;
  more?: boolean;
  moved?: boolean;
  prefix?: SnapshotPrefix;
  extended?: boolean;
  unconfirmedCounts?: boolean;
}

// A snapshot's event sequence does not advance when a time gate opens.
// Remember the first future gate across all accepted pages. Each row is
// checked once, even when Load more follows many cursors. A page without
// timing data is safe on legacy gateways only if no gate depends on it.
function nextReadinessChange(page: WorkGraphSnapshotResult, capturedAt: number): number | null {
  let earliest = Infinity;
  for (const item of page.items ?? []) {
    if (item.status && item.status !== "open" && item.status !== "in_progress") continue;
    if (!item.not_before && !item.snoozed_until && !item.due_at && !item.claim?.lease_expires_at) continue;
    for (const value of [item.not_before, item.snoozed_until, item.due_at, item.claim?.lease_expires_at]) {
      if (!value) continue;
      const at = Date.parse(value);
      if (!Number.isFinite(at) || !Number.isFinite(capturedAt)) return null;
      if (at > capturedAt) earliest = Math.min(earliest, at);
    }
  }
  return earliest;
}

function sameReadinessWindow(items: WorkGraphWireItem[], from?: string, to?: string): boolean {
  const captured = Date.parse(from ?? "");
  const next = nextReadinessChange({ items }, captured);
  if (next === null) return false;
  if (from == null && to == null) return true; // Legacy gateway without time gates.
  const at = Date.parse(to ?? "");
  return captured <= at && at < next;
}

function scopeOf(page: WorkGraphSnapshotResult | null) {
  return { realm_id: page?.realm_id, namespace: page?.namespace, all_namespaces: page?.all_namespaces };
}

function sameScope(first: WorkGraphLedgerRead["scope"], page: WorkGraphSnapshotResult): boolean {
  return first?.realm_id === page.realm_id && first?.namespace === page.namespace
    && Boolean(first?.all_namespaces) === Boolean(page.all_namespaces);
}

// The first operational page has the server's readiness for the whole
// namespace, even when a blocker is on another page. Never infer readiness
// from the partial edge set. Only mount an interim view on a slow continuation.
async function whileOpening(
  request: ReturnType<WorkGraphSnapshotReader>, first: WorkGraphSnapshotResult,
  ids: ReadonlySet<string | undefined>, nextChange: number | null,
  pending: (page: WorkGraphLedgerRead | null) => void,
) {
  let shown = false;
  const timer = setTimeout(() => {
    if (!first.operational || !first.truncated || first.changed_since_anchor
      || !first.items?.length || first.items.length !== ids.size || ids.has(undefined) || ids.has("")
      || !Array.isArray(first.ready_item_ids) || !Number.isFinite(Date.parse(first.captured_at ?? ""))
      || first.event_high_water_mark == null || first.anchor_event_seq !== first.event_high_water_mark
      || first.total_items == null || first.total_items <= ids.size || nextChange !== Infinity) return;
    const ready = new Set(first.ready_item_ids);
    if (first.items.some(item => !item.id || typeof item.operational?.ready !== "boolean"
      || item.operational.ready !== ready.has(item.id))) return;
    shown = true;
    pending(workingSetFrom({ result: first }, first.items.length));
  }, 64);
  try {
    return await request;
  } finally {
    clearTimeout(timer);
    if (shown) pending(null);
  }
}

async function snapshotWindow(
  read: WorkGraphSnapshotReader,
  params: { limit: number; include_terminal?: boolean; statuses?: string[] },
  maxPages: number,
  previous?: SnapshotPrefix,
  canRestart = true,
  pending?: WorkGraphPanelReadOptions["onOpeningPage"],
): Promise<SnapshotWindow> {
  const pageLimit = Number.isSafeInteger(maxPages) && maxPages > 0 ? maxPages : WORKGRAPH_INITIAL_PAGES;
  const resume = previous && previous.visited.size + 1 < pageLimit ? previous : undefined;
  const first = resume?.result ?? await read(params);
  if (!first?.next_cursor || first.truncated === false || !params.limit) return { result: first };

  const pages = [first];
  const visited = new Set(resume?.visited);
  const seen = new Set(first.items?.map(item => item.id));
  const anchor = first.anchor_event_seq ?? first.event_high_water_mark;
  let cursor: string | undefined = first.next_cursor;
  const restart = () => snapshotWindow(read, params, pageLimit, undefined, false);
  let moved = false;
  let capturedAt = Date.parse(first.captured_at ?? "");
  let nextChange = nextReadinessChange(first, capturedAt);
  while (cursor && visited.size + 1 < pageLimit) {
    visited.add(cursor);
    const request = read({ ...params, cursor });
    const page = pending && pages.length === 1
      ? await whileOpening(request, first, seen, nextChange, pending)
      : await request;
    // The cursor orders items by last update. A moved item could
    // otherwise be missed, counted twice, or lose a dependency. Keep
    // only the coherent prefix and label it until the next refresh.
    const ids = new Set(page?.items?.map(item => item.id));
    if (!page || page.changed_since_anchor
      || (resume && (page.anchor_event_seq !== anchor || page.event_high_water_mark !== anchor))
      || (anchor !== undefined && (page.anchor_event_seq ?? page.event_high_water_mark) !== anchor)
      || (anchor !== undefined && page.event_high_water_mark !== undefined && page.event_high_water_mark !== anchor)
      || (first.total_items !== undefined && page.total_items !== first.total_items)
      || !sameScope(first, page)
      || !page.items?.length || ids.size !== page.items.length
      || page.items.some(item => !item.id || seen.has(item.id))) {
      moved = true;
      cursor = undefined;
      break;
    }
    // Judge earlier answers at this page's server time. Its own rows
    // have already been judged at that time, even if a gate just opened.
    const at = Date.parse(page.captured_at ?? "");
    const gate = nextReadinessChange(page, at);
    const undated = !resume && !first.captured_at && !page.captured_at;
    if (gate === null || nextChange === null || !(undated || (capturedAt <= at && at < nextChange))) {
      if (canRestart) return restart();
      moved = true;
      cursor = undefined;
      break;
    }
    capturedAt = at;
    nextChange = Math.min(nextChange, gate);
    for (const item of page.items) seen.add(item.id);
    pages.push(page);
    cursor = page.truncated === false ? undefined : page.next_cursor;
    if (cursor && visited.has(cursor)) {
      moved = true;
      cursor = undefined;
      break;
    }
  }
  const last = pages[pages.length - 1];
  // A continuation after an operator pause may be stale. Start over
  // once, using the usual bounded walk. Refusals still propagate.
  if (resume && moved) return restart();
  // Each continuation contributes edges to earlier pages as well as
  // its internal edges. Keep that evidence with the rows it describes.
  const result = {
    ...first,
    // Require agreement across the walk, including any reused prefix.
    finished_counts: !moved && pages.every(page => {
      const counts = countsOnPage(page);
      return counts && counts.total === first.finished_counts?.total && counts.failed === first.finished_counts.failed;
    }) ? first.finished_counts : undefined,
    supports_disposition: pages.every(page => page.supports_disposition === true),
    supports_wait_note: pages.every(page => page.supports_wait_note === true),
    captured_at: last.captured_at ?? first.captured_at,
    event_high_water_mark: last.event_high_water_mark ?? first.event_high_water_mark,
    items: pages.flatMap(page => page.items ?? []),
    edges: pages.flatMap(page => page.edges ?? []),
    attention: pages.flatMap(page => page.attention ?? []),
    ready_item_ids: pages.every(page => Array.isArray(page.ready_item_ids))
      ? pages.flatMap(page => page.ready_item_ids ?? []) : undefined,
    truncated: moved || cutOf(last, params.limit) || (first.total_items !== undefined && seen.size < first.total_items),
    next_cursor: cursor,
  };
  const reusable = cursor && !moved && !first.changed_since_anchor && anchor != null
    && first.anchor_event_seq === anchor && first.event_high_water_mark === anchor
    && first.total_items != null && first.total_items > seen.size && seen.size === result.items.length
    && !seen.has(undefined) && !seen.has("") && result.captured_at;
  return {
    result, more: Boolean(cursor), moved, extended: Boolean(resume),
    // A partial or conflicting answer invalidates cached figures even
    // when the open IDs did not change. Legacy pages omit counts entirely.
    unconfirmedCounts: !result.finished_counts && pages.some(page => page.finished_counts != null),
    prefix: reusable ? { result, visited } : undefined,
  };
}

/// The working set never requests finished rows.
export async function readWorkGraphWorkingSet(
  read: WorkGraphSnapshotReader, limit: number, maxPages = WORKGRAPH_INITIAL_PAGES,
): Promise<WorkGraphLedgerRead> {
  return workingSetFrom(await snapshotWindow(read, { limit }, maxPages), limit);
}

function workingSetFrom({ result: live, more, moved }: SnapshotWindow, limit: number): WorkGraphLedgerRead {
  const items = live?.items ?? [];
  const truncated = cutOf(live, limit);
  return {
    scope: scopeOf(live),
    operational: live?.operational,
    supportsDisposition: live?.supports_disposition,
    supportsWaitNote: live?.supports_wait_note,
    items,
    edges: live?.edges ?? [],
    attention: live?.attention ?? [],
    readyItemIds: Array.isArray(live?.ready_item_ids) ? live.ready_item_ids : null,
    capturedAt: live?.captured_at ?? null,
    eventHighWaterMark: live?.event_high_water_mark,
    truncated,
    total: null,
    liveTotal: typeof live?.total_items === "number" ? live.total_items : truncated ? null : items.length,
    liveComplete: !truncated,
    finishedHeld: false,
    more, moved,
  };
}

/// A refusal or failure of any page is the caller's to show.
export async function readWorkGraphLedger(
  read: WorkGraphSnapshotReader, limit: number, maxPages = WORKGRAPH_INITIAL_PAGES,
): Promise<WorkGraphLedgerRead> {
  const all = await snapshotWindow(read, { include_terminal: true, limit }, maxPages);
  return (await ledgerFrom(all, read, limit, maxPages)).ledger;
}

async function ledgerFrom(
  all: SnapshotWindow, read: WorkGraphSnapshotReader, limit: number, maxPages: number,
): Promise<{ ledger: WorkGraphLedgerRead; counts?: WorkGraphFinishedCounts | null }> {
  const first = all.result;
  const items = first?.items ?? [];
  const truncated = cutOf(first, limit);
  const total = typeof first?.total_items === "number" ? first.total_items : null;
  const base = {
    operational: first?.operational,
    supportsDisposition: first?.supports_disposition,
    supportsWaitNote: first?.supports_wait_note,
    capturedAt: first?.captured_at ?? null,
    eventHighWaterMark: first?.event_high_water_mark,
    scope: scopeOf(first),
    truncated,
    total,
    finishedHeld: true,
  };
  if (!truncated) {
    return { ledger: {
      ...base,
      items,
      edges: first?.edges ?? [],
      attention: first?.attention ?? [],
      readyItemIds: Array.isArray(first?.ready_item_ids) ? first.ready_item_ids : null,
      liveTotal: items.filter((item) => !FINISHED.has(item.status || "open")).length,
      liveComplete: true,
    } };
  }

  // The working set: the snapshot leaves terminal rows out unless asked.
  const working = await snapshotWindow(read, { limit }, maxPages);
  const live = working.result;
  const liveItems = live?.items ?? [];
  const liveIds = idsOf(liveItems);
  // An item both reads hold is the later read's. An open item found only
  // in history can survive a partial read, but not a changed ledger, a
  // crossed time gate or a complete working set that no longer lists it.
  const historyOnly = items.filter(item => !item.id || !liveIds.has(item.id));
  const liveComplete = !cutOf(live, limit);
  const markChanged = first?.event_high_water_mark !== live?.event_high_water_mark;
  if (!live || working.moved || !sameScope(first ?? undefined, live)
    || (historyOnly.some(item => !FINISHED.has(item.status || "open"))
      && (liveComplete || markChanged || !sameReadinessWindow(historyOnly, first?.captured_at, live.captured_at)))) {
    return { ledger: {
      ...base, items, edges: first?.edges ?? [], attention: first?.attention ?? [],
      readyItemIds: first?.ready_item_ids ?? null, liveTotal: null, liveComplete: false, moved: true,
    } };
  }
  const joined = [...historyOnly, ...liveItems];
  const edgeKey = (edge: WorkGraphWireEdge) => `${edge.kind ?? ""}\u0000${edge.from_id ?? ""}\u0000${edge.to_id ?? ""}`;
  const edges = new Map<string, WorkGraphWireEdge>();
  for (const edge of [...(first?.edges ?? []), ...(live?.edges ?? [])]) edges.set(edgeKey(edge), edge);
  const attention = new Map<string, WorkGraphWireBinding>();
  let unnamed = 0;
  for (const binding of [...(first?.attention ?? []), ...(live?.attention ?? [])]) {
    attention.set(binding.binding_id || `unnamed-${unnamed++}`, binding);
  }
  const firstReady = Array.isArray(first?.ready_item_ids) ? first.ready_item_ids : null;
  const liveReady = Array.isArray(live?.ready_item_ids) ? live.ready_item_ids : null;
  // Readiness of an item the later read holds is the later read's.
  const readyItemIds = firstReady || liveReady
    ? [...(firstReady ?? []).filter((id) => !liveIds.has(id)), ...(liveReady ?? [])]
    : null;
  const ledger = {
    ...base,
    supportsDisposition: base.supportsDisposition === true && live.supports_disposition === true,
    supportsWaitNote: base.supportsWaitNote === true && live.supports_wait_note === true,
    items: joined,
    edges: [...edges.values()],
    attention: [...attention.values()],
    readyItemIds,
    capturedAt: live.captured_at ?? base.capturedAt,
    eventHighWaterMark: live.event_high_water_mark ?? base.eventHighWaterMark,
    liveTotal: live.total_items ?? null,
    liveComplete,
    more: all.more || working.more,
    moved: all.moved || (first?.event_high_water_mark != null && live.event_high_water_mark != null && markChanged),
  };
  // A truncated history also reads the working set. Its scoped totals can
  // save a separate count request only when the two snapshots agree.
  const counts = !ledger.moved && first?.operational && !first.changed_since_anchor
    && first.anchor_event_seq === first.event_high_water_mark && !markChanged
    ? countsOnPage(live) : null;
  return { ledger, counts };
}

/// How many finished items the runtime holds for this reader, and how many
/// of them failed. (Not by every status: each count is a read, and a read
/// costs the runtime a pass over the ledger.)
export interface WorkGraphFinishedCounts {
  /// Completed, cancelled and failed items together.
  total: number;
  failed: number;
}

// An operational runtime can count the terminal items it already judged
// while selecting the live rows. Fall back to the two scoped reads for
// older servers, ambiguous snapshots or incomplete answers.
function countsOnPage(page: WorkGraphSnapshotResult): WorkGraphFinishedCounts | null {
  const counts = page.finished_counts;
  if (!counts || !page.operational || !page.realm_id || !page.namespace || page.all_namespaces
    || page.changed_since_anchor || !Number.isSafeInteger(page.event_high_water_mark)
    || page.event_high_water_mark !== page.anchor_event_seq || !Number.isSafeInteger(page.total_items)
    || (page.total_items ?? -1) < (page.items?.length ?? 0)
    || !Number.isSafeInteger(counts.total) || !Number.isSafeInteger(counts.failed)
    || counts.failed < 0 || counts.failed > counts.total) return null;
  return { total: counts.total, failed: counts.failed };
}

/// Asks the runtime how many items finished, in two reads that ask for no
/// item (`limit: 0`; `total_items` is the count): every item of every
/// status, of which the unfinished ones (`liveTotal`, from the read of the
/// working set) are taken off, and the failed ones. Null from a runtime
/// that does not say how many items match (it predates the field); the
/// first answer without it ends the asking.
export async function readWorkGraphFinishedCounts(
  read: WorkGraphSnapshotReader,
  liveTotal: number | null,
  snapshot: WorkGraphSnapshotResult,
  superseded?: () => boolean,
): Promise<WorkGraphFinishedCounts | null> {
  if (liveTotal === null) return null;
  // A count describes the rows already on screen only if the runtime
  // answered for the same ledger and revision. Legacy snapshots can
  // omit the mark throughout, never just on one side of the comparison.
  const anchor = snapshot.anchor_event_seq ?? snapshot.event_high_water_mark;
  const matches = (answer: WorkGraphSnapshotResult) => sameScope(snapshot, answer)
    && !answer.changed_since_anchor && answer.event_high_water_mark === snapshot.event_high_water_mark
    && (answer.anchor_event_seq ?? answer.event_high_water_mark) === anchor;
  const all = await read({ include_terminal: true, limit: 0 });
  if (typeof all?.total_items !== "number" || !matches(all)) return null;
  // Let an already dispatched read finish, including any refusal. If
  // the next request replaces these counts, leave both figures unknown.
  if (superseded?.()) return null;
  const failed = await read({ include_terminal: true, statuses: ["failed"], limit: 0 });
  if (typeof failed?.total_items !== "number" || !matches(failed)) return null;
  const total = Math.max(0, all.total_items - liveTotal);
  return { total, failed: Math.min(failed.total_items, total) };
}

/// What one read of the panel remembers for the next: the counts of
/// finished items and the working set they were read beside, the items
/// asked for by id that the runtime did not give, and the ones it gave.
export interface WorkGraphPanelReadMemory {
  /// Only the last unfinished cursor walk, scoped like the original request.
  prefix?: SnapshotPrefix & { finished: boolean; limit: number };
  /// The ids of the working set when the counts were read; null when no
  /// count is held.
  countedIds: ReadonlySet<string> | null;
  finishedCounts: WorkGraphFinishedCounts | null;
  /// Identifies counts safe to reuse when extending the same snapshot.
  countedMark?: number | null;
  countedScope?: WorkGraphLedgerRead["scope"];
  /// When the counts were read, on the reader's clock; null or absent when
  /// no count is held.
  countedAt?: number | null;
  /// Items a person had open that the runtime did not give this reader by
  /// id: while they are still asked for they are not read again.
  unreadable?: ReadonlySet<string>;
  /// The items read by id, as the runtime last gave them: the copy that
  /// stays among the items when a later read of one fails.
  keptItems?: ReadonlyMap<string, WorkGraphWireItem>;
}

export interface WorkGraphPanelRead {
  ledger: WorkGraphLedgerRead;
  /// The runtime's counts when all finished rows are not available.
  /// Null with a complete ledger or a runtime that does not count.
  finishedCounts: WorkGraphFinishedCounts | null;
  memory: WorkGraphPanelReadMemory;
  /// The ids of the items read on their own (`keep`): the read of the items
  /// did not hold them. They are in `ledger.items`, without their links.
  kept: string[];
}

/// Reads one item by its id: the item, or null when the runtime says this
/// reader has no such item. Rejects when the read itself failed.
export type WorkGraphItemReader = (itemId: string) => Promise<WorkGraphWireItem | null>;

/// Whether a failed read of one item (`meta/workgraph/get`) is taken as the
/// runtime's word that the item is not there for this caller. The door
/// answers an id no item holds and an item the caller is not shown alike,
/// with the WorkGraph's own refusal (`-32000`, `data.kind`
/// `workgraph_error`); a caller with no access to the WorkGraph is answered
/// `-32030`. The door gives every other failure of the WorkGraph service
/// that same code and kind (a store fault among them), and nothing but the
/// answer's text tells them apart, which is not read: such a fault on this
/// read is taken for the refusal too, and the item is let go. Every other
/// answered error (the WorkGraph unavailable, a gateway fault, which shares
/// the code `-32000` under another kind or none) and a failure without an
/// answer say nothing about the item: the read failed.
export function workGraphItemReadRefused(error: unknown): boolean {
  const rpc = (error as { rpcError?: { code?: unknown; data?: { kind?: unknown } | null } | null } | null | undefined)?.rpcError;
  if (!rpc) return false;
  if (rpc.code === -32030) return true;
  return rpc.code === -32000 && rpc.data?.kind === "workgraph_error";
}

export interface WorkGraphPanelReadOptions {
  limit: number;
  maxPages?: number;
  /// Only Load more can resume a cursor. All refreshes restart at page one.
  extend?: boolean;
  /// A person asked for finished items: read their rows.
  finished: boolean;
  /// Include failed items outside the mixed window when the Failed filter is on.
  includeFailures?: boolean;
  /// "always": a person's own refresh counts the finished items anew.
  /// "changed": a refresh after a signal counts them only when an item
  /// joined or left the working set since they were counted.
  counts: "always" | "changed";
  /// Under "changed": count again as well when the last count is this old.
  /// An item that is created and finished between two reads never joins the
  /// working set as the panel sees it, so no change says to count it; a
  /// refresh that answers a signal about the ledger names an age
  /// (`WORKGRAPH_COUNT_AGE_MS`), and the count is then at most that old
  /// while the ledger keeps changing. Absent: the age counts for nothing.
  countsOlderThanMs?: number | null;
  /// The clock the age is read on; the system's by default.
  now?: () => number;
  previous: WorkGraphPanelReadMemory | null;
  /// A link opening the panel can name an item outside the working set.
  openingItem?: string;
  /// A transient, incomplete page during initial navigation. Removed
  /// before accepting, refusing or restarting the cursor walk.
  onOpeningPage?: (page: WorkGraphLedgerRead | null) => void;
  /// Finished rows for the queue only, withdrawn before settling or on scope drift.
  onHistoryPreview?: (page: HistoryPreview | null) => void;
  /// First open only. Publish after paging, and again if a linked
  /// item outside the snapshot has to be read by id.
  /// The same read remains in flight until the optional counts settle.
  onInitialWorkingSet?: (read: WorkGraphPanelRead) => void;
  /// A fresh working set on a later read, before optional counts. Page
  /// extensions and history still publish only their completed result.
  onRefreshedWorkingSet?: (read: WorkGraphPanelRead) => void;
  /// A queued refresh will count afresh or fetch history itself.
  initialCountsSuperseded?: () => boolean;
  /// Items a person has open. They are held whatever their status: one that
  /// the read of the items does not hold (it finished, or it was never
  /// among them) is read by its id, so an open drawer stays open and a link
  /// to a finished item opens it without the finished rows being read.
  keep?: readonly string[];
  readItem?: WorkGraphItemReader;
}

/// How old the count of finished items may get while signals about the
/// ledger keep coming: a refresh that answers one counts again once the last
/// count is this old. Each count is two passes over the ledger on the
/// gateway.
export const WORKGRAPH_COUNT_AGE_MS = 60_000;

function sameIds(left: ReadonlySet<string> | null, right: ReadonlySet<string>): boolean {
  if (!left || left.size !== right.size) return false;
  for (const id of right) if (!left.has(id)) return false;
  return true;
}

const idsOf = (items: readonly WorkGraphWireItem[]): Set<string> =>
  new Set(items.map((item) => item.id).filter((id): id is string => typeof id === "string" && id !== ""));

/// Adds the items of `keep` that `ledger` lacks, each read by its id. An
/// item the runtime does not give is remembered for as long as it is asked
/// for, and not read again; a read that failed is skipped this time.
async function keepItems(
  ledger: WorkGraphLedgerRead,
  options: WorkGraphPanelReadOptions,
): Promise<{
  ledger: WorkGraphLedgerRead;
  kept: string[];
  unreadable: ReadonlySet<string>;
  keptItems: ReadonlyMap<string, WorkGraphWireItem>;
}> {
  const requested = new Set(options.keep);
  if (options.openingItem) requested.add(options.openingItem);
  const wanted = [...requested].filter((id) => id !== "");
  const unreadable = new Set([...(options.previous?.unreadable ?? [])].filter((id) => wanted.includes(id)));
  const keptItems = new Map<string, WorkGraphWireItem>();
  if (!options.readItem || wanted.length === 0) return { ledger, kept: [], unreadable, keptItems };
  const held = idsOf(ledger.items);
  const kept: string[] = [];
  const extra: WorkGraphWireItem[] = [];
  for (const id of wanted) {
    if (held.has(id) || unreadable.has(id)) continue;
    let item: WorkGraphWireItem | null;
    try {
      item = await options.readItem(id);
    } catch {
      // A read that failed says nothing about the item. The copy an earlier
      // read by id gave stays, and the item is read again next time. Without
      // such a copy (the item was among the items until now, and this is the
      // first read of it by id) it is not among the items this time: the row
      // the items held is of a state that no longer holds.
      const copy = options.previous?.keptItems?.get(id);
      if (copy) {
        extra.push(copy);
        keptItems.set(id, copy);
      }
      continue;
    }
    if (item && item.id === id) {
      extra.push(item);
      kept.push(id);
      keptItems.set(id, item);
    } else {
      unreadable.add(id);
    }
  }
  return {
    ledger: extra.length ? {
      ...ledger,
      items: [...ledger.items, ...extra],
      outsideSnapshotIds: [...keptItems.keys()],
    } : ledger,
    kept,
    unreadable,
    keptItems,
  };
}

/** The failure filter should find an old failure even if recent
 * completions filled the history window. Only request failure rows
 * when someone is looking for them. The status-specific snapshot
 * cannot describe all links back to earlier pages, so keep the cut. */
async function readOlderFailures(
  read: WorkGraphSnapshotReader, ledger: WorkGraphLedgerRead, options: WorkGraphPanelReadOptions,
  counts?: WorkGraphFinishedCounts | null,
): Promise<{ ledger: WorkGraphLedgerRead; finishedCounts: WorkGraphFinishedCounts | null }> {
  const { total, liveTotal, more, moved, eventHighWaterMark } = ledger;
  if (!more || moved || total == null || liveTotal == null || total <= liveTotal) {
    return { ledger, finishedCounts: null };
  }
  const finished = total - liveTotal;
  const previous = options.previous;
  const known = counts?.total === finished ? counts
    : eventHighWaterMark != null && previous?.countedMark === eventHighWaterMark
    && sameScope(previous.countedScope, ledger.scope ?? {})
    && previous.finishedCounts?.total === finished ? previous.finishedCounts : null;
  if (known && (!options.includeFailures || !hasUnloadedFailures(ledger, known))) {
    return { ledger, finishedCounts: known };
  }
  const params = { include_terminal: true, statuses: ["failed"], limit: options.includeFailures ? options.limit : 0 };
  const page = await snapshotWindow(read, params, options.maxPages ?? WORKGRAPH_INITIAL_PAGES);
  const failed = page.result;
  if (!failed || !sameScope(ledger.scope, failed) || failed.event_high_water_mark !== eventHighWaterMark
    || page.moved || failed.changed_since_anchor) {
    return { ledger: { ...ledger, moved: true }, finishedCounts: known };
  }
  const finishedCounts = typeof failed.total_items === "number"
    ? { total: finished, failed: Math.min(finished, failed.total_items) } : known;
  if (!options.includeFailures || !failed.items?.length) return { ledger, finishedCounts };

  const ids = idsOf(ledger.items);
  const extra = new Set<string>();
  const items = [...ledger.items];
  for (const item of failed.items) {
    if (!item.id || item.status !== "failed" || ids.has(item.id) || extra.has(item.id)) continue;
    extra.add(item.id);
    items.push(item);
  }
  if (!extra.size) return { ledger, finishedCounts };
  const edges = (failed.edges ?? []).filter(edge => extra.has(edge.from_id ?? "") || extra.has(edge.to_id ?? ""));
  const attention = (failed.attention ?? []).filter(binding => extra.has(binding.work_ref?.item_id ?? ""));
  return {
    ledger: { ...ledger, items, edges: [...ledger.edges, ...edges], attention: [...ledger.attention, ...attention] },
    finishedCounts,
  };
}

export function hasUnloadedFailures(ledger: WorkGraphLedgerRead, counts: WorkGraphFinishedCounts | null) {
  if (!counts?.failed) return false;
  let left = counts.failed;
  for (const item of ledger.items) {
    if (item.status === "failed" && --left <= 0) return false;
  }
  return true;
}

/// One read of the panel: the working set and, when they are due, the counts
/// of finished items; or, once a person asked for finished items, their rows.
/// An item a person has open is read by its id when the items lack it.
export async function readWorkGraphPanel(
  read: WorkGraphSnapshotReader,
  options: WorkGraphPanelReadOptions,
): Promise<WorkGraphPanelRead> {
  const preview = options.onHistoryPreview;
  const scope = options.previous?.countedScope;
  if (!preview || !scope?.realm_id || !scope.namespace || scope.all_namespaces
    || !options.finished || options.extend || options.includeFailures || options.openingItem || options.keep?.length) {
    return readPanel(read, options);
  }
  let first = true;
  let shown = 0;
  let mark: number | undefined;
  const clear = () => {
    if (shown) preview(null);
    shown = 0;
    mark = undefined;
  };
  const show = (page: WorkGraphSnapshotResult) => {
    const items = page.items?.filter(item => FINISHED.has(item.status ?? ""));
    if (!items || items.length <= shown) return;
    shown = items.length;
    preview({ items, capturedAt: page.captured_at ?? null });
  };
  try {
    return await readPanel(async params => {
      const opening = first;
      first = false;
      // A time boundary forced a restart. Withdraw the old rows even
      // while the new request is in flight.
      if (!opening && params.include_terminal && !params.cursor && !params.statuses) clear();
      const page = await read(params);
      if (!page?.operational || !sameScope(scope, page) || page.changed_since_anchor
        || !Number.isSafeInteger(page.event_high_water_mark) || page.anchor_event_seq !== page.event_high_water_mark
        || !Number.isFinite(Date.parse(page.captured_at ?? "")) || (!opening && page.event_high_water_mark !== mark)
        || (params.include_terminal && (!page.items?.length
          || page.items.some(item => item.realm_id !== scope.realm_id || item.namespace !== scope.namespace)))) {
        clear();
      } else if (opening && page.truncated && page.next_cursor && page.items?.length
          && page.total_items != null && page.total_items > page.items.length
          && idsOf(page.items).size === page.items.length) {
        mark = page.event_high_water_mark ?? undefined;
        show(page);
      }
      return page;
    }, options, window => {
      // Publish the rest of the verified History window while the live
      // working set loads. Raw cursor replies can be stale or overlap.
      if (window.moved) clear();
      // A prior Load more can grow a visit's page budget. Don't render
      // an unbounded intermediate copy on a subsequent refresh.
      else if (mark != null && window.prefix?.visited.size === 1) show(window.prefix.result);
    });
  } finally {
    clear();
  }
}

async function readPanel(
  read: WorkGraphSnapshotReader, options: WorkGraphPanelReadOptions,
  onHistoryWindow?: (window: SnapshotWindow) => void,
): Promise<WorkGraphPanelRead> {
  const { finished, limit, maxPages = WORKGRAPH_INITIAL_PAGES } = options;
  const saved = options.extend && options.counts === "changed" ? options.previous?.prefix : undefined;
  const window = await snapshotWindow(
    read, finished ? { include_terminal: true, limit } : { limit }, maxPages,
    saved?.finished === finished && saved.limit === limit ? saved : undefined,
    true,
    !finished && !options.previous && !options.extend && !options.openingItem && !options.keep?.length
      ? options.onOpeningPage : undefined,
  );
  const prefix = window.prefix && { ...window.prefix, finished, limit };
  if (finished) {
    onHistoryWindow?.(window);
    const history = await ledgerFrom(window, read, limit, maxPages);
    const { ledger, finishedCounts } = await readOlderFailures(read, history.ledger, options, history.counts);
    const held = await keepItems(ledger, options);
    return {
      ledger: held.ledger,
      finishedCounts,
      memory: {
        prefix: ledger.moved ? undefined : prefix,
        countedIds: null, finishedCounts, countedMark: ledger.eventHighWaterMark, countedScope: ledger.scope, countedAt: null,
        unreadable: held.unreadable, keptItems: held.keptItems,
      },
      kept: held.kept,
    };
  }
  const workingSet = workingSetFrom(window, limit);
  const ids = idsOf(workingSet.items);
  const previous = options.previous;
  const now = (options.now ?? Date.now)();
  // An item that finished left the working set and one that was created
  // joined it: either changes the counts. A change inside an unfinished item
  // changes none. An item created and finished between two reads changes
  // them unseen: for that, a count as old as the age the caller names is
  // read again.
  const aged = typeof options.countsOlderThanMs === "number"
    && typeof previous?.countedAt === "number"
    && now - previous.countedAt >= options.countsOlderThanMs;
  const extended = window.extended && previous?.countedMark === workingSet.eventHighWaterMark;
  const snapshot = window.result;
  const embedded = snapshot && !workingSet.moved ? countsOnPage(snapshot) : null;
  const due = snapshot?.finished_counts != null || window.unconfirmedCounts
    || options.counts === "always" || !previous?.finishedCounts || aged
    || !snapshot || !sameScope(previous.countedScope, snapshot)
    || (!extended && !sameIds(previous.countedIds, ids));
  const result = (
    held: Awaited<ReturnType<typeof keepItems>>,
    finishedCounts: WorkGraphFinishedCounts | null,
  ): WorkGraphPanelRead => ({
    ledger: held.ledger,
    finishedCounts,
    memory: {
      prefix, finishedCounts, unreadable: held.unreadable, keptItems: held.keptItems,
      countedIds: finishedCounts ? ids : null,
      countedAt: finishedCounts ? (due ? now : previous.countedAt) : null,
      countedMark: due ? workingSet.eventHighWaterMark : previous.countedMark,
      countedScope: workingSet.scope,
    },
    kept: held.kept,
  });
  const count = due && snapshot && !workingSet.moved && !snapshot.changed_since_anchor && workingSet.liveTotal !== null;
  const publish = previous ? options.onRefreshedWorkingSet : options.onInitialWorkingSet;
  const openingLink = !previous && options.openingItem && !options.keep?.length && !ids.has(options.openingItem);
  const publishEarly = count && !options.extend && (!embedded || openingLink) ? publish : undefined;
  // A new link can show the working set while its by-id read is pending.
  // Once rows are published the host applies only counts from the return
  // value, so also publish the held row or refusal, even with inline counts.
  if (openingLink && publishEarly) {
    publishEarly(result({ ledger: workingSet, kept: [], unreadable: new Set(), keptItems: new Map() }, embedded));
  }
  const early = publishEarly ? await keepItems(workingSet, options) : null;
  if (early) publishEarly?.(result(early, embedded));
  let counts = due ? embedded : previous.finishedCounts;
  if (count && !embedded) {
    try {
      counts = await readWorkGraphFinishedCounts(
        read, workingSet.liveTotal, snapshot, early && !previous ? options.initialCountsSuperseded : undefined,
      );
    } catch (error) {
      // A denial revokes the panel. An optional count failure leaves the
      // authorized rows usable, with no cached count to suppress a retry.
      if (jsonRpcErrorCode(error) === -32030) throw error;
    }
  }
  return result(early ?? await keepItems(workingSet, options), counts);
}

/// What the panel says when the ledger did not fit its read; null when it
/// did. `held` and `finishedHeld` count the items the panel holds.
export function workGraphLedgerNotice(
  ledger: Pick<WorkGraphLedgerRead, "truncated" | "total" | "liveComplete" | "moved"> & {
    liveTotal?: number | null;
    /// Absent: finished rows are held (the read of a panel that predates
    /// the working-set read).
    finishedHeld?: boolean;
  },
  held: number,
  finishedHeld: number,
  unseenFailures = 0,
): string | null {
  if (!ledger.truncated) return null;
  if (ledger.moved) return "The ledger changed while loading. Refresh to check for missing items.";
  const missing = unseenFailures > 0
    ? unseenFailures === 1 ? "1 failure is outside this page. " : `${unseenFailures.toLocaleString()} failures are outside this page. `
    : "";
  const note = missing + "Counts and search cover loaded items.";
  const amount = (loaded: number, total: number | null | undefined) => typeof total === "number" && total > loaded
    ? `${loaded.toLocaleString()} of ${total.toLocaleString()}`
    : `the first ${loaded.toLocaleString()}`;
  if (ledger.finishedHeld === false) {
    return `Showing ${amount(held, ledger.liveTotal)} open items. ${note}`;
  }
  if (ledger.total != null && held >= ledger.total) {
    return "All items loaded. Some links between pages may be missing.";
  }
  if (ledger.liveComplete) {
    const total = typeof ledger.total === "number" ? ledger.total - (held - finishedHeld) : null;
    if (!finishedHeld) {
      const outside = total === 1 ? "1 finished item is" : total && total > 0 ? `${total.toLocaleString()} finished items are` : "Finished items are";
      return `Only open items loaded. ${outside} outside this page. ${note}`;
    }
    return `All open items and ${amount(finishedHeld, total)} finished items loaded. ${note}`;
  }
  return `Showing ${amount(held, ledger.total)} items. ${note}`;
}

// ── Activity ─────────────────────────────────────────────────────────────

/// `meta/workgraph/events` params for the recent-events window. The runtime
/// returns events ASCENDING from `after_seq`, cut at `limit`, so a bare
/// `{limit}` query pins the OLDEST window once the ledger outgrows it. The
/// window starts `limit` events behind the snapshot's
/// `event_high_water_mark` instead; a null or absent mark (fresh store or
/// older runtime) falls back to the bare query.
export function workGraphEventsParams(
  eventHighWaterMark: number | null | undefined,
  limit: number,
): { limit: number; after_seq?: number } {
  if (typeof eventHighWaterMark === "number" && Number.isFinite(eventHighWaterMark)) {
    return { limit, after_seq: Math.max(0, Math.floor(eventHighWaterMark) - limit) };
  }
  return { limit };
}

export type WorkGraphEventsReader = (
  params: { limit: number; after_seq?: number },
) => Promise<WorkGraphEventsResult | null>;

/// How many pages one read of the activity follows before it says it was cut.
export const WORKGRAPH_ACTIVITY_PAGES = 4;

export interface WorkGraphActivityRead {
  /// The events read, newest first.
  events: WorkGraphWireEvent[];
  /// The read is not the whole recent window: a page was cut and the pages
  /// behind it were not all read, or the runtime gave no answer. Events
  /// newer than the ones here may exist, so an empty `events` is then not
  /// "no activity".
  cut: boolean;
  /// The read began at the start of the ledger. Otherwise it began `limit`
  /// sequence numbers behind the snapshot's mark, and that mark also counts
  /// events this read does not return: an empty answer then says that the
  /// recent window holds no event, not that the ledger holds none.
  fromStart: boolean;
}

/// Reads the ledger's recent events for the panel's activity. A page the
/// runtime cut (at its limit or at its size budget) is followed by its
/// cursor, for at most `maxPages` pages; what is then still unread is said
/// (`cut`), never taken for the end. A runtime that does not say whether it
/// cut is asked once more behind a full page.
export async function readWorkGraphActivity(
  read: WorkGraphEventsReader,
  options: { highWaterMark: number | null | undefined; limit: number; maxPages?: number },
): Promise<WorkGraphActivityRead> {
  const maxPages = Math.max(1, options.maxPages ?? WORKGRAPH_ACTIVITY_PAGES);
  let params = workGraphEventsParams(options.highWaterMark, options.limit);
  const fromStart = typeof params.after_seq !== "number" || params.after_seq <= 0;
  const events: WorkGraphWireEvent[] = [];
  let cut = false;
  for (let page = 0; page < maxPages; page += 1) {
    const answer = await read(params);
    if (!answer) {
      cut = true;
      break;
    }
    const pageEvents = answer.events ?? [];
    events.push(...pageEvents);
    const more = typeof answer.truncated === "boolean" ? answer.truncated : pageEvents.length >= params.limit;
    if (!more) {
      cut = false;
      break;
    }
    // More follow: continue behind the cursor, or behind the last event read.
    cut = true;
    const last = pageEvents[pageEvents.length - 1]?.seq;
    const next = typeof answer.next_after_seq === "number"
      ? answer.next_after_seq
      : typeof last === "number" ? last : null;
    if (next === null || (typeof params.after_seq === "number" && next <= params.after_seq)) break;
    params = { limit: params.limit, after_seq: next };
  }
  return { events: [...events].reverse(), cut, fromStart };
}
