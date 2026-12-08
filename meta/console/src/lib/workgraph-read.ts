import type {
  WorkGraphSnapshotResult,
  WorkGraphWireBinding,
  WorkGraphWireEdge,
  WorkGraphWireItem,
} from "../types";

/// What the WorkGraph panel reads of the ledger. One page of every status,
/// most recently updated first, is the whole ledger while it fits a page.
/// When it does not, the cut drops the items updated longest ago, which are
/// the open ones nobody touched, in favour of recently finished ones: then
/// the unfinished items are read on their own (the snapshot's default, the
/// working set) and joined in, so open work is never pushed out of the panel
/// by a long history. The runtime shapes every answer for its caller; this
/// only joins what it answered.

export interface WorkGraphLedgerRead {
  items: WorkGraphWireItem[];
  edges: WorkGraphWireEdge[];
  attention: WorkGraphWireBinding[];
  /// The runtime's ready ids; null when it sends none (the panel derives
  /// readiness itself).
  readyItemIds: string[] | null;
  capturedAt: string | null;
  eventHighWaterMark: number | null | undefined;
  /// The page of every status was cut: finished items beyond it are not held.
  truncated: boolean;
  /// Items of every status the runtime holds for this reader; null when it
  /// does not say.
  total: number | null;
  /// Unfinished items the runtime holds; known when they were read on their
  /// own and the runtime says, or when the first page was the whole ledger.
  liveTotal: number | null;
  /// Every unfinished item is held.
  liveComplete: boolean;
}

export type WorkGraphSnapshotReader = (
  params: { include_terminal?: boolean; limit: number },
) => Promise<WorkGraphSnapshotResult | null>;

const FINISHED = new Set(["completed", "cancelled", "failed"]);

function cutOf(snapshot: WorkGraphSnapshotResult | null, limit: number): boolean {
  // The runtime's own word decides; one that predates the field leaves a
  // full page as a page that may have more behind it.
  if (typeof snapshot?.truncated === "boolean") return snapshot.truncated;
  return (snapshot?.items?.length ?? 0) >= limit;
}

/// Reads the ledger through `read` (one `meta/workgraph/snapshot` call per
/// invocation). A refusal or failure of either read is the caller's to show.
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

/// What the panel says when the ledger did not fit one read; null when it
/// did. `held` and `finishedHeld` count the items the panel holds.
export function workGraphLedgerNotice(
  ledger: Pick<WorkGraphLedgerRead, "truncated" | "total" | "liveComplete">,
  held: number,
  finishedHeld: number,
): string | null {
  if (!ledger.truncated) return null;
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
