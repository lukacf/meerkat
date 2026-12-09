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
/// Once a person asks for finished items: one page of every status, most
/// recently updated first. When that page is cut it drops the items updated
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
}

export type WorkGraphSnapshotReader = (
  params: { include_terminal?: boolean; limit: number; statuses?: string[] },
) => Promise<WorkGraphSnapshotResult | null>;

const FINISHED = new Set<string>(["completed", "cancelled", "failed"]);

function cutOf(snapshot: WorkGraphSnapshotResult | null, limit: number): boolean {
  // The runtime's own word decides; one that predates the field leaves a
  // full page as a page that may have more behind it.
  if (typeof snapshot?.truncated === "boolean") return snapshot.truncated;
  return (snapshot?.items?.length ?? 0) >= limit;
}

/// The default read: the working set (one `meta/workgraph/snapshot` call
/// that asks for no finished row).
export async function readWorkGraphWorkingSet(read: WorkGraphSnapshotReader, limit: number): Promise<WorkGraphLedgerRead> {
  const live = await read({ limit });
  const items = live?.items ?? [];
  const truncated = cutOf(live, limit);
  return {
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
  };
}

/// Reads the ledger with its finished rows through `read` (one
/// `meta/workgraph/snapshot` call per invocation). A refusal or failure of
/// either read is the caller's to show.
export async function readWorkGraphLedger(read: WorkGraphSnapshotReader, limit: number): Promise<WorkGraphLedgerRead> {
  const first = await read({ include_terminal: true, limit });
  const items = first?.items ?? [];
  const truncated = cutOf(first, limit);
  const total = typeof first?.total_items === "number" ? first.total_items : null;
  const base = {
    capturedAt: first?.captured_at ?? null,
    eventHighWaterMark: first?.event_high_water_mark,
    truncated,
    total,
    finishedHeld: true,
  };
  if (!truncated) {
    return {
      ...base,
      items,
      edges: first?.edges ?? [],
      attention: first?.attention ?? [],
      readyItemIds: Array.isArray(first?.ready_item_ids) ? first.ready_item_ids : null,
      liveTotal: items.filter((item) => !FINISHED.has(item.status || "open")).length,
      liveComplete: true,
    };
  }

  // The working set: the snapshot leaves terminal rows out unless asked.
  const live = await read({ limit });
  const liveItems = live?.items ?? [];
  const liveIds = new Set(liveItems.map((item) => item.id).filter((id): id is string => typeof id === "string" && id !== ""));
  // An item both reads hold is the later read's.
  const joined = [...items.filter((item) => !item.id || !liveIds.has(item.id)), ...liveItems];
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
  return {
    ...base,
    items: joined,
    edges: [...edges.values()],
    attention: [...attention.values()],
    readyItemIds,
    capturedAt: live?.captured_at ?? base.capturedAt,
    eventHighWaterMark: typeof live?.event_high_water_mark === "number" ? live.event_high_water_mark : base.eventHighWaterMark,
    liveTotal: typeof live?.total_items === "number" ? live.total_items : null,
    liveComplete: !cutOf(live, limit),
  };
}

/// How many finished items the runtime holds for this reader, and how many
/// of them failed. (Not by every status: each count is a read, and a read
/// costs the runtime a pass over the ledger.)
export interface WorkGraphFinishedCounts {
  /// Completed, cancelled and failed items together.
  total: number;
  failed: number;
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
): Promise<WorkGraphFinishedCounts | null> {
  if (liveTotal === null) return null;
  const all = await read({ include_terminal: true, limit: 0 });
  if (typeof all?.total_items !== "number") return null;
  const failed = await read({ include_terminal: true, statuses: ["failed"], limit: 0 });
  if (typeof failed?.total_items !== "number") return null;
  const total = Math.max(0, all.total_items - liveTotal);
  return { total, failed: Math.min(failed.total_items, total) };
}

/// What one read of the panel remembers for the next: the counts of
/// finished items and the working set they were read beside, the items
/// asked for by id that the runtime did not give, and the ones it gave.
export interface WorkGraphPanelReadMemory {
  /// The ids of the working set when the counts were read; null when no
  /// count is held.
  countedIds: ReadonlySet<string> | null;
  finishedCounts: WorkGraphFinishedCounts | null;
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
  /// The runtime's counts of finished items, when the working set alone was
  /// read. Null with finished rows held (the rows say), and from a runtime
  /// that does not count.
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
  /// A person asked for finished items: read their rows.
  finished: boolean;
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
  const wanted = [...new Set(options.keep ?? [])].filter((id) => id !== "");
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
    ledger: extra.length ? { ...ledger, items: [...ledger.items, ...extra] } : ledger,
    kept,
    unreadable,
    keptItems,
  };
}

/// One read of the panel: the working set and, when they are due, the counts
/// of finished items; or, once a person asked for finished items, their rows.
/// An item a person has open is read by its id when the items lack it.
export async function readWorkGraphPanel(
  read: WorkGraphSnapshotReader,
  options: WorkGraphPanelReadOptions,
): Promise<WorkGraphPanelRead> {
  if (options.finished) {
    const held = await keepItems(await readWorkGraphLedger(read, options.limit), options);
    return {
      ledger: held.ledger,
      finishedCounts: null,
      memory: { countedIds: null, finishedCounts: null, countedAt: null, unreadable: held.unreadable, keptItems: held.keptItems },
      kept: held.kept,
    };
  }
  const workingSet = await readWorkGraphWorkingSet(read, options.limit);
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
  const due = options.counts === "always" || !previous?.finishedCounts || !sameIds(previous.countedIds, ids) || aged;
  const finishedCounts = due ? await readWorkGraphFinishedCounts(read, workingSet.liveTotal) : previous.finishedCounts;
  const countedIds = due ? (finishedCounts ? ids : null) : previous.countedIds;
  const countedAt = due ? (finishedCounts ? now : null) : previous.countedAt ?? null;
  const held = await keepItems(workingSet, options);
  return {
    ledger: held.ledger,
    finishedCounts,
    memory: { countedIds, finishedCounts, countedAt, unreadable: held.unreadable, keptItems: held.keptItems },
    kept: held.kept,
  };
}

/// What the panel says when the ledger did not fit its read; null when it
/// did. `held` and `finishedHeld` count the items the panel holds.
export function workGraphLedgerNotice(
  ledger: Pick<WorkGraphLedgerRead, "truncated" | "total" | "liveComplete"> & {
    liveTotal?: number | null;
    /// Absent: finished rows are held (the read of a panel that predates
    /// the working-set read).
    finishedHeld?: boolean;
  },
  held: number,
  finishedHeld: number,
): string | null {
  if (!ledger.truncated) return null;
  if (ledger.finishedHeld === false) {
    return typeof ledger.liveTotal === "number" && ledger.liveTotal > held
      ? `Showing ${held} of ${ledger.liveTotal} open items: more are open than one read returns. The figures count the ones shown.`
      : `Showing the first ${held} open items; the runtime holds more. The figures count the ones shown.`;
  }
  if (ledger.liveComplete) {
    const finishedTotal = typeof ledger.total === "number" ? ledger.total - (held - finishedHeld) : null;
    const finished = finishedTotal !== null && finishedTotal > finishedHeld
      ? `the ${finishedHeld} most recently updated of ${finishedTotal} finished ones`
      : `the ${finishedHeld} most recently updated finished ones`;
    return `Every open item is here, and ${finished}. The figures count the items here.`;
  }
  return typeof ledger.total === "number" && ledger.total > held
    ? `Showing ${held} of ${ledger.total} items: more are open than one read returns. The figures count the ones shown.`
    : `Showing the first ${held} items; the runtime holds more. The figures count the ones shown.`;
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
