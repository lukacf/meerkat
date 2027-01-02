import type { WorkGraphOperational, WorkGraphWireEvent, WorkGraphWireItem, WorkGraphWireOwner } from "../types";
import type { WorkGraphPanelData } from "../panels/WorkGraphPanel";
import { isWorkGraphTerminal, workGraphItemOwner, workGraphStatusWord } from "./workgraph-layout";
import { formatWorkGraphTimestamp } from "./workgraph-time";

const MANUAL_BLOCK = "Manually blocked. Use Unblock to return to open. Prerequisites and time limits still apply.";

export const QUEUE_SCOPES = {
  current: "Current", ready: "Ready", queued: "Queued", active: "Executing", held: "Held claims", waiting: "Waiting",
  stale: "Stale", indefinite: "No expiry", backlog: "Backlog", release: "Release", history: "History",
};
export type QueueScope = keyof typeof QUEUE_SCOPES;
export const QUEUE_HINTS: Record<QueueScope, string> = {
  current: "Unfinished items. Ready work comes first, then claims to check, waiting work and held items.",
  ready: "The snapshot reports these items ready to claim or reclaim.",
  queued: "Bound flow tasks observed pending. Message queues are separate.",
  active: "Bound runs observed executing at the indicated time. The holder may be different from the executor.",
  held: "Claims still in force at the snapshot, including those without an expiry.",
  waiting: "Items marked blocked, waiting on visible work or deferred to a later time.",
  stale: "Expired leases and claims flagged for review by the runtime’s progress policy.",
  indefinite: "Claims with no expiry. Review whether the holder still needs each claim.",
  backlog: "Open items without a claim, including work that must wait.",
  release: "Unfinished items labelled release or release: followed by a name.",
  history: "Completed, failed and cancelled items, most recently ended first.",
};

type Lease = "none" | "held" | "indefinite" | "expired" | "unknown";
type Party = { name: string; key: string };
export interface QueueRow {
  id: string;
  item: WorkGraphWireItem;
  title: string;
  /** Parsed once per snapshot. NaN keeps the existing ID tie-break for missing or invalid dates. */
  createdAt: number;
  holder?: Party;
  originalHolder?: Party;
  assigned?: Party;
  lease: Lease;
  state: string;
  reason: string;
  evidenceAt?: number;
  progressAt?: number;
  stale?: boolean;
  run?: WorkGraphOperational["running"];
  queued?: WorkGraphOperational["queued"];
  scopes: QueueScope[];
}

const time = (stamp?: string) => typeof stamp === "string" ? Date.parse(stamp) : NaN;
const valid = (text?: string) => typeof text === "string" && !!text.trim();
const scopeMatches = (a: WorkGraphWireItem, b: WorkGraphWireItem) =>
  valid(a.realm_id) && valid(a.namespace) && a.realm_id === b.realm_id && a.namespace === b.namespace;
const date = (at: number) => formatWorkGraphTimestamp(new Date(at).toISOString(), { date: true, seconds: true });

// A display name, member alias or session suffix cannot identify an owner.
// Even identical keys from different namespaces remain separate.
function party(owner: WorkGraphWireOwner | undefined, item: WorkGraphWireItem): Party | undefined {
  const key = owner?.key;
  if (!key?.id || !valid(key.id) || !key.kind || !valid(key.kind)) return;
  const name = workGraphItemOwner({ owner })?.name || "Unknown";
  const scope = scopeMatches(item, item) ? [item.realm_id, item.namespace] : [null, item.id];
  return { key: JSON.stringify([...scope, key.kind, key.id]), name: `${name} (${key.kind})` };
}

function leaseOf(item: WorkGraphWireItem, holder: Party | undefined, at: number): Lease {
  if (!item.claim) return "none";
  const start = time(item.claim.claimed_at);
  if (!holder || !Number.isFinite(start) || start > at) return "unknown";
  if (item.claim.lease_expires_at === undefined) return "indefinite";
  const end = time(item.claim.lease_expires_at);
  if (!Number.isFinite(end) || end < start) return "unknown";
  return end <= at ? "expired" : "held";
}

function observation(item: WorkGraphWireItem, lease: Lease): WorkGraphOperational | undefined {
  const op = item.operational;
  if (!op?.work_ref || !scopeMatches(item, op.work_ref) || op.work_ref.item_id !== item.id
    || !Number.isSafeInteger(item.revision) || item.revision! < 1 || item.revision !== op.revision
    || !Array.isArray(op.waiting_on) || typeof op.ready !== "boolean") return;
  const expected = lease === "none" ? "unclaimed" : lease === "held" ? "leased" : lease;
  if (lease === "unknown" || expected !== op.claim) return;
  return op;
}

export function scopedWorkState(item: WorkGraphWireItem, items: Map<string, WorkGraphWireItem>, at: number) {
  return projectedState(observation(item, leaseOf(item, party(item.claim?.owner, item), at)), item, items, at);
}

function projectedState(op: WorkGraphOperational | undefined, item: WorkGraphWireItem,
  items: Map<string, WorkGraphWireItem>, at: number): Pick<QueueRow, "state" | "reason" | "run" | "queued"> {
  const unknown = { state: "Unknown", reason: item.claim ? "Ask the holder for a progress update." : "Refresh to check readiness." };
  if (!op) return unknown;
  if (op.state === "executing" || op.state === "queued") {
    // The gateway verifies the bound attempt against the running flow.
    // Its observation can be later than the ledger's capture time.
    if (op.running && op.queued) return unknown;
    const run = op.state === "queued" ? op.queued : op.running;
    if (!run || !valid(run.mob_id) || !valid(run.run_id) || !valid(run.flow_id)
        || !Number.isFinite(time(run.observed_at)) || time(run.observed_at) < time(item.created_at)) return unknown;
    if (op.state === "queued") return { state: "Queued",
      reason: `Flow ${run.flow_id} observed pending · ${date(time(run.observed_at))}`, queued: run };
    return { state: "Executing", reason: `Flow ${run.flow_id} observed running · ${date(time(run.observed_at))}`, run };
  }
  if (op.queued || op.running) return unknown;
  if (op.ready && op.state === "ready") return { state: "Ready",
    reason: op.claim === "expired" ? "Lease expired. Ready to reclaim." : "Ready to claim." };
  if (op.state !== "waiting" && op.state !== "deferred") return unknown;
  const reasons = new Set<string>();
  for (const wait of op.waiting_on ?? []) {
    switch (wait?.kind) {
      case "blocked": reasons.add(MANUAL_BLOCK); break;
      case "child_join": reasons.add("Review required child outcomes."); break;
      case "unresolved_blocker": {
        const blocker = wait.item_id && items.get(wait.item_id);
        reasons.add(blocker && scopeMatches(item, blocker)
          ? `Needs ${blocker.title || "a prerequisite"} · ${workGraphStatusWord(blocker.status)}`
          : "Unresolved prerequisite");
        break;
      }
      case "due_at":
      case "not_before":
      case "snoozed_until":
        if (time(wait.at) > at) reasons.add((wait.kind === "snoozed_until" ? "Snoozed until " : "Recheck after ") + date(time(wait.at)));
        break;
    }
  }
  return { state: op.state === "waiting" ? "Waiting" : "Deferred",
    reason: [...reasons].join(" · ") || "Reason unavailable. Refresh to check readiness." };
}

// WorkGraph appends one ref before recording evidence_added. Require the
// same ref at that position on today's visible item. Never project a past
// title, holder, summary, actor or run onto the current row.
function evidenceTimes(events: readonly WorkGraphWireEvent[], items: Map<string, WorkGraphWireItem>, at: number) {
  const times = new Map<string, number>();
  for (const event of events) {
    if (event?.kind !== "evidence_added" || !event.item_id) continue;
    const item = items.get(event.item_id);
    const when = time(event.at);
    const before = (event.payload as { item?: WorkGraphWireItem } | null)?.item;
    if (!item || !before || before.id !== item.id || !scopeMatches(item, before) || !scopeMatches(item, event)
      || !Number.isFinite(when) || when > at || when < time(item.created_at) || when > time(item.updated_at)
      || !Number.isSafeInteger(before.revision) || !Number.isSafeInteger(item.revision)
      || before.revision! < 1 || before.revision! > item.revision!) continue;
    const refs = before.evidence_refs;
    if (!Array.isArray(refs) || !refs.length || !Array.isArray(item.evidence_refs)) continue;
    const added = refs[refs.length - 1];
    const present = item.evidence_refs[refs.length - 1];
    if (present && valid(added?.id) && valid(added?.kind) && added.id === present.id && added.kind === present.kind) {
      times.set(event.item_id, Math.max(when, times.get(event.item_id) ?? -Infinity));
    }
  }
  return times;
}

function disposition(item: WorkGraphWireItem, lease: Lease, dependency: string | undefined,
  ready: boolean | undefined, at: number): Pick<QueueRow, "state" | "reason"> {
  const status = item.status;
  if (status && isWorkGraphTerminal(status)) {
    return { state: workGraphStatusWord(status), reason: Number.isFinite(time(item.terminal_at))
      ? "Ended " + date(time(item.terminal_at)) : "End time unknown" };
  }
  const unknown = { state: "Unknown", reason: "Check this item in a fresh snapshot." };
  if (status !== "open" && status !== "in_progress" && status !== "blocked") return unknown;
  if (status === "blocked") return { state: "Waiting", reason: dependency ? `${MANUAL_BLOCK} · ${dependency}` : MANUAL_BLOCK };
  if (dependency) return { state: "Waiting", reason: dependency };
  const gates = [item.due_at, item.not_before, item.snoozed_until].filter(v => v !== undefined).map(time);
  if (gates.some(t => !Number.isFinite(t))) return unknown;
  const earliest = Math.max(...gates);
  if (earliest > at) return { state: "Deferred", reason: "Check readiness again after " + date(earliest) };
  if (lease === "unknown" || (status === "open" && lease !== "none")) return unknown;
  if (status === "in_progress") {
    if (lease === "none") return { state: "Unknown", reason: "Marked in progress but no claim is visible." };
    if (lease !== "expired") return ready ? unknown : { state: "Held", reason: "Confirm progress with the holder." };
  }
  if (ready === undefined) return { state: "Unknown", reason: "Readiness unavailable. Refresh to check." };
  if (ready) return lease === "expired"
    ? { state: "Ready", reason: "Lease expired. Ready to reclaim." }
    : { state: "Ready", reason: "Ready to claim." };
  return { state: "Unknown", reason: "The runtime did not report this ready. Reason unknown." };
}

// The queue depends on the authorized snapshot and activity. The optional
// finished counts and refresh indicators only change its controls.
type QueueSnapshot = Pick<WorkGraphPanelData,
  "items" | "edges" | "readyItemIds" | "outsideSnapshotIds" | "unreadableItemIds" |
  "operational" | "capturedAt" | "events" | "activity" | "denied" | "unavailable" | "moved" | "error"
>;

export function workQueue(data: QueueSnapshot) {
  const at = time(data.capturedAt ?? undefined);
  if (data.denied || data.unavailable || data.moved || data.error || !Number.isFinite(at)) return null;
  const items = new Map<string, WorkGraphWireItem>();
  const excluded = new Set([...(data.outsideSnapshotIds ?? []), ...(data.unreadableItemIds ?? [])]);
  let incomplete = false;
  for (const item of data.items) {
    const id = item?.id;
    if (!id || !valid(id)) { incomplete = true; continue; }
    if (excluded.has(id)) continue;
    if (items.has(id)) {
      items.delete(id);
      excluded.add(id);
      incomplete = true;
    } else items.set(id, item);
  }
  const dependencies = new Map<string, string>();
  for (const edge of data.edges) {
    if ((edge?.kind !== "blocks" && edge?.kind !== "parent")
      || !edge.from_id || !edge.to_id || edge.from_id === edge.to_id) continue;
    const blocked = items.get(edge.to_id);
    const blocker = items.get(edge.from_id);
    if (!blocked || !blocker || !scopeMatches(blocker, blocked) || !scopeMatches(edge, blocked)
      || dependencies.has(edge.to_id)) continue;
    if (edge.kind === "parent") {
      // A failed or cancelled child's effect depends on its join policy.
      if (["open", "blocked", "in_progress"].includes(blocker.status ?? "")) {
        dependencies.set(edge.to_id, `Unfinished child · ${blocker.title || "Untitled work item"}`);
      }
    } else if (["open", "blocked", "in_progress", "failed", "cancelled"].includes(blocker.status ?? "")) {
      dependencies.set(edge.to_id, `Needs ${blocker.title || "a prerequisite"} · ${workGraphStatusWord(blocker.status)}`);
    }
  }
  const evidence = evidenceTimes(!data.activity || data.activity.state === "read" ? data.events : [], items, at);
  const readiness = Array.isArray(data.readyItemIds) ? new Set(data.readyItemIds) : undefined;
  const rows: QueueRow[] = [];
  const names = new Map<string, Map<string, number>>();
  const originalNames = new Map<string, string>();
  for (const [id, item] of items) {
    const terminal = isWorkGraphTerminal(item.status ?? "");
    const originalHolder = party(item.claim?.owner, item);
    const lease = leaseOf(item, originalHolder, at);
    const op = observation(item, lease);
    // Only the runtime can resolve a session. Principal keys are immutable.
    const alias = item.claim?.owner?.key?.kind === "session" && op?.display_holder?.kind === "agent"
      ? party({ key: op.display_holder }, item) : undefined;
    const holder = alias ?? originalHolder;
    const assigned = party(item.owner, item);
    if (originalHolder) originalNames.set(originalHolder.key, originalHolder.name);
    const info = terminal || (!data.operational && !item.operational)
      ? disposition(item, lease, dependencies.get(id), readiness?.has(id), at)
      : projectedState(op, item, items, at);
    const progress = time(op?.progress_at);
    const createdAt = time(item.created_at);
    const since = item.claim ? time(item.claim.claimed_at) : createdAt;
    const progressAt = progress >= since && progress <= at ? progress : undefined;
    const stale = typeof op?.stale === "boolean" ? op.stale : undefined;
    const scopes: QueueScope[] = terminal ? ["history"] : ["current"];
    if (!terminal) {
      if (info.state === "Ready") scopes.push("ready");
      if (info.state === "Waiting" || info.state === "Deferred") scopes.push("waiting");
      if (lease === "expired" || stale) scopes.push("stale");
      if (lease === "indefinite") scopes.push("indefinite");
      if (lease === "held" || lease === "indefinite") scopes.push("held");
      if (info.state === "Executing") scopes.push("active");
      if (info.state === "Queued") scopes.push("queued");
      if (item.status === "open" && lease === "none") scopes.push("backlog");
      if (item.labels?.some(label => label === "release" || /^release:\S/.test(label))) scopes.push("release");
    }
    rows.push({ id, title: item.title || "Untitled work item", item, createdAt, holder, assigned, lease,
      ...info, scopes, evidenceAt: evidence.get(id), progressAt, stale, originalHolder });
  }
  // Prefer a member's own label on every verified session. Distinct
  // principals with a shared display name remain individually selectable.
  for (const row of rows) for (const person of [row.holder, row.assigned]) {
    if (!person) continue;
    person.name = originalNames.get(person.key) ?? person.name;
    const keys = names.get(person.name) ?? new Map<string, number>();
    if (!keys.has(person.key)) keys.set(person.key, keys.size + 1);
    names.set(person.name, keys);
  }
  for (const row of rows) for (const person of [row.holder, row.assigned]) {
    if (!person) continue;
    const keys = names.get(person.name)!;
    if (keys.size > 1) person.name += ` · ${keys.get(person.key)}`;
  }
  return { rows, incomplete };
}

const priority = (row: QueueRow) => row.item.priority === "high" ? 0 : row.item.priority === "low" ? 2 : 1;
const legacyEvidence = (row: QueueRow) => row.item.operational ? -Infinity : row.evidenceAt ?? -Infinity;
const action = (row: QueueRow) => row.state === "Ready" ? 0 : row.scopes.includes("stale") ? 1
  : row.state === "Waiting" ? 2 : row.state === "Deferred" ? 3 : 4;
export function queueOrder(a: QueueRow, b: QueueRow) {
  if (a.scopes[0] === "history" && b.scopes[0] === "history") {
    const ended = (row: QueueRow) => Number.isFinite(time(row.item.terminal_at)) ? time(row.item.terminal_at) : -Infinity;
    return ended(b) - ended(a) || a.id.localeCompare(b.id);
  }
  return action(a) - action(b) || priority(a) - priority(b) ||
    (b.progressAt ?? -Infinity) - (a.progressAt ?? -Infinity) ||
    legacyEvidence(b) - legacyEvidence(a) ||
    a.createdAt - b.createdAt || a.id.localeCompare(b.id);
}
