import type { WorkGraphPanelData } from "../panels/WorkGraphPanel";
import type { WorkGraphWireItem } from "../types";
import { isWorkGraphTerminal, workGraphBlockerResolved, workGraphStatusWord } from "./workgraph-layout";
import { workOrderMark, type WorkOrderRead } from "./work-orders";
import { workOrderPartyName, workOrderTaken, type ListedWorkOrder } from "./work-orders-list";
import { scopedWorkState } from "./workgraph-queue";

export interface HandoffContext {
  /** Only the selected team's authorized snapshot. A hosted team's orders
   * must never be matched to items from the launch team's graph. */
  graph?: WorkGraphPanelData;
  mobId?: string | null;
  standing?: unknown;
  refresh?: () => void;
  /** Reading the graph is a separate, explicit choice on this panel. */
  checkWork?: () => void;
  workRead?: "loading" | "unavailable" | "denied";
}

type Raw = Record<string, unknown>;
function object(value: unknown): Raw | undefined {
  return value && typeof value === "object" && !Array.isArray(value) ? value as Raw : undefined;
}
function count(value: unknown): number | undefined {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : undefined;
}
function text(value: unknown): string | undefined {
  return typeof value === "string" && value.trim() ? value.trim() : undefined;
}
function word(value: unknown): string | undefined {
  return typeof value === "string" && /^[a-z][a-z_]*$/.test(value) ? value.replaceAll("_", " ") : undefined;
}

export interface TeamStanding {
  standing: string;
  members?: { standing: string; read: number };
  runs?: number;
  parked?: number;
}

/** Only the mob's explicit verdict can say that the team was idle. Neither
 * member observations nor aggregate admission counts identify any order. */
export function teamStanding({ mobId, standing }: HandoffContext): TeamStanding {
  const raw = object(standing);
  if (!mobId || !raw || raw.mob_id !== mobId) return { standing: "unknown" };
  const members = object(raw.members_standing);
  if (raw.members_standing !== undefined || (Array.isArray(raw.causes) && raw.causes.includes("members_not_visible"))) {
    const read = count(members?.members_read);
    if (!read) return { standing: "unknown" };
    const value = members?.standing;
    return { standing: "unknown", members: { read, standing: value === "idle" || value === "busy" ? value : "unknown" } };
  }
  const counts = object(raw.counts);
  return { standing: word(raw.standing) ?? "unknown", runs: count(counts?.runs), parked: count(counts?.parked_admission) };
}

interface Dependency {
  title: string;
  status: string;
  relation: "Prerequisite" | "Child";
  unresolved: boolean;
}

export interface Handoff {
  acceptance: string;
  outcome?: string;
  stale: boolean;
  blocked: boolean;
  item?: string;
  holder?: string;
  dependencies?: Dependency[];
  note?: string;
  activity?: "Running" | "Queued";
  observation?: string;
  waiting?: string;
}

export interface HandoffReport {
  rows: Map<string, Handoff>;
  coverage: string;
  capturedAt?: number;
  unconfirmedParents: number;
}

function ledger({ graph, checkWork, workRead }: HandoffContext) {
  const capturedAt = Date.parse(graph?.capturedAt ?? "");
  const items = new Map<string, WorkGraphWireItem>();
  const edges = new Map<string, Map<string, Dependency["relation"]>>();
  const unavailable = (coverage: string) => ({ items, edges, coverage, capturedAt: undefined });
  if (workRead === "loading") return unavailable("Reading WorkGraph");
  if (workRead === "denied" || graph?.denied) return unavailable("No access to WorkGraph");
  if (workRead === "unavailable") return unavailable("WorkGraph unavailable");
  if (!graph) return unavailable(checkWork ? "No work snapshot to compare" : "WorkGraph unavailable for this team");
  if (graph.unavailable) return unavailable("WorkGraph unavailable");
  if (graph.error || graph.moved) return unavailable("WorkGraph out of date");
  if (graph.refreshing) return unavailable("Reading WorkGraph");
  if (!Number.isFinite(capturedAt) || !Array.isArray(graph.items) || !Array.isArray(graph.edges)) {
    return unavailable("WorkGraph snapshot unavailable");
  }

  // Neither an item's title cache nor an item kept by an earlier by-id
  // read is authority for its current claim, links or status.
  const excluded = new Set([...(graph.outsideSnapshotIds ?? []), ...(graph.unreadableItemIds ?? [])]);
  for (const item of graph.items) {
    const id = item?.id;
    if (!id || excluded.has(id)) continue;
    if (items.has(id)) {
      items.delete(id);
      excluded.add(id);
    } else items.set(id, item);
  }
  for (const edge of graph.edges) {
    const from = edge?.from_id;
    const to = edge?.to_id;
    if (!from || !to || from === to || !items.has(from) || !items.has(to)) continue;
    if (edge.kind !== "blocks" && edge.kind !== "parent") continue;
    if ((edge.realm_id !== undefined && edge.realm_id !== items.get(to)?.realm_id)
        || (edge.namespace !== undefined && edge.namespace !== items.get(to)?.namespace)) continue;
    const links = edges.get(to) ?? new Map();
    if (edge.kind === "blocks" || !links.has(from)) {
      links.set(from, edge.kind === "blocks" ? "Prerequisite" : "Child");
    }
    edges.set(to, links);
  }
  const partial = graph.truncated || graph.more || graph.liveComplete !== true || graph.readingMore || excluded.size > 0;
  const coverage = partial ? "Partial WorkGraph snapshot" : graph.finishedHeld === false ? "Open work only" : "Visible work";
  return { items, edges, coverage, capturedAt };
}

function sameScope(item: WorkGraphWireItem, order: WorkOrderRead): boolean {
  return Boolean(order.realmId?.trim() && order.namespace?.trim()) &&
    item.realm_id === order.realmId && item.namespace === order.namespace;
}

function statusOf(item: WorkGraphWireItem): string {
  return item.status && ["open", "blocked", "in_progress", "completed", "failed", "cancelled"].includes(item.status)
    ? workGraphStatusWord(item.status) : "Unknown";
}

/** The order records consent. A separately read claim can corroborate or
 * contradict the holder, but even a matching claim never implies consent. */
function describe(
  listed: ListedWorkOrder, graph: ReturnType<typeof ledger>, memberTitle: (owner: string) => string | undefined,
): Handoff {
  const { order } = listed;
  const mark = workOrderMark(order);
  const { subject } = order;
  const accepted = workOrderTaken(listed);
  const row: Handoff = {
    acceptance: mark === "not_known" ? "Unknown" : accepted ? "Recorded"
      : mark === "offered" ? "Awaiting acceptance" : "No acceptance shown",
    stale: mark === "stale_accepted" || mark === "run_out",
    blocked: false,
  };
  if (mark === "closed") row.outcome = word(order.closure?.outcome) ?? "Unknown";
  if (subject.kind !== "item" || order.acceptor.kind === "counterpart") {
    row.note = subject.kind === "proposed" && mark === "offered"
      ? "This offer proposes new work. No item has been created by acceptance."
      : "No local work item is identified.";
    return row;
  }
  if (graph.capturedAt === undefined) {
    row.note = graph.coverage + ". The item’s holder and dependencies are unknown.";
    return row;
  }
  const item = graph.items.get(subject.itemId);
  if (!item || !sameScope(item, order)) {
    row.note = "No matching item in the visible snapshot. Its holder and dependencies are unknown.";
    return row;
  }
  const revision = count(item.revision);
  if (revision === undefined || subject.itemRevision === undefined) {
    row.note = "The item revision could not be checked.";
    return row;
  }
  if (revision < subject.itemRevision || (order.updatedAtMs !== undefined && order.updatedAtMs > graph.capturedAt)) {
    row.note = "The work snapshot predates the order. Refresh to compare them.";
    return row;
  }

  row.item = statusOf(item);
  const terminal = isWorkGraphTerminal(item.status ?? "");
  row.blocked = item.status === "blocked";
  row.dependencies = [];
  for (const [id, relation] of graph.edges.get(subject.itemId) ?? []) {
    const dependency = graph.items.get(id);
    if (!dependency || !sameScope(dependency, order)) continue;
    const status = statusOf(dependency);
    // A parent edge alone says nothing about the child's join policy.
    const unresolved = !terminal && row.item !== "Unknown" && relation === "Prerequisite" &&
      status !== "Unknown" && !workGraphBlockerResolved(dependency);
    row.dependencies.push({ title: text(dependency.title) || "Untitled work item", relation, status, unresolved });
    if (unresolved) row.blocked = true;
  }

  const claim = item.claim;
  const key = claim?.owner?.key;
  const expiry = claim?.lease_expires_at === undefined ? undefined : Date.parse(claim.lease_expires_at);
  if (terminal) row.holder = "Item ended";
  else if (!claim) row.holder = "No claim shown";
  else if (expiry !== undefined && expiry <= graph.capturedAt) row.holder = "Lease expired";
  else if (!text(key?.kind) || !text(key?.id) || (expiry !== undefined && !Number.isFinite(expiry)) || row.item === "Unknown") {
    row.holder = "Unknown";
  } else {
    row.holder = text(claim.owner?.display_name) || workOrderPartyName(
      { kind: "local", ownerKind: key.kind, ownerId: key.id }, memberTitle,
    );
    const expected = mark === "accepted" ? order.acceptor : mark === "offered" ? order.offerer : null;
    if (expected?.kind === "local" && (expected.ownerKind !== key.kind || expected.ownerId !== key.id)) {
      row.note = "The snapshot shows a different holder. Refresh before acting.";
    } else if (mark === "accepted" && expected?.kind === "local") {
      const observed = scopedWorkState(item, graph.items, graph.capturedAt);
      const flow = observed.run ?? observed.queued;
      if (flow && Date.parse(flow.observed_at!) >= Math.max(Date.parse(claim.claimed_at ?? ""), order.updatedAtMs ?? 0)) {
        row.activity = observed.run ? "Running" : "Queued";
        row.observation = `${flow.mob_id} / ${flow.flow_id} / ${flow.run_id} · ${flow.observed_at}`;
      }
      if (observed.state === "Waiting" || observed.state === "Deferred") row.waiting = observed.reason;
    }
  }
  if (mark === "offered" && revision !== subject.itemRevision) {
    row.note = "The item changed after the offer. Review the current revision.";
  } else if (mark === "accepted" && (terminal || !claim || (expiry !== undefined && expiry <= graph.capturedAt))) {
    row.note = "The snapshot does not confirm the accepted order’s holder. Refresh before acting.";
  }
  return row;
}

export function handoffReport(
  orders: readonly ListedWorkOrder[], context: HandoffContext, memberTitle: (owner: string) => string | undefined,
): HandoffReport {
  const graph = ledger(context);
  const rows = new Map(orders.map((listed) => [listed.order.id, describe(listed, graph, memberTitle)]));
  const linked = new Set(orders.flatMap(({ order }) => {
    if (order.subject.kind !== "item" || order.acceptor.kind === "counterpart") return [];
    const item = graph.items.get(order.subject.itemId);
    return item && sameScope(item, order) ? [order.subject.itemId] : [];
  }));
  const parents = new Set<string>();
  for (const [id, edges] of graph.edges) {
    const parent = graph.items.get(id);
    if (!parent?.namespace || !parent.realm_id || !["open", "in_progress", "blocked"].includes(parent.status ?? "")) continue;
    for (const [childId, relation] of edges) {
      const child = graph.items.get(childId);
      if (relation === "Child" && child?.namespace === parent.namespace && child.realm_id === parent.realm_id &&
          ["open", "in_progress", "blocked"].includes(child.status ?? "") && !linked.has(childId)) parents.add(id);
    }
  }
  return { rows, coverage: graph.coverage, capturedAt: graph.capturedAt, unconfirmedParents: parents.size };
}
