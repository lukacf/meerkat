import { createConsoleId } from "./id";
import type { QueueRow } from "./workgraph-queue";

type Pin = { id: string; expected_revision: number };
export type WorkSelection = Pin & { realm: string; namespace: string };
export type GroupAction = "consolidate" | "supersede" | "cancel";
export type WorkDisposition = {
  namespace: string;
  key: string;
  action: GroupAction;
  items: Pin[];
  retained?: Pin;
  reason: string;
};
export type DispositionApi = {
  principal: string;
  send: (request: WorkDisposition) => Promise<unknown>;
};

export function selectWork(row: QueueRow): WorkSelection | undefined {
  const { revision, realm_id: realm, namespace, status } = row.item;
  if (!realm?.trim() || !namespace?.trim() || !Number.isSafeInteger(revision) || revision! < 1
    || !["open", "in_progress", "blocked"].includes(status ?? "")) return;
  return { realm, namespace, id: row.id, expected_revision: revision! };
}

export function sameScope(a: WorkSelection, b: WorkSelection) {
  return a.realm === b.realm && a.namespace === b.namespace;
}

export function groupPreview(selection: WorkSelection[], action: GroupAction, retain: string, reason: string) {
  const why = reason.trim();
  if (!why || new TextEncoder().encode(why).length > 512 || /[\p{Cc}\u2028\u2029]/u.test(why)) return;
  const distinct = new Set(selection.map(s => s.id));
  if (!selection.length || distinct.size !== selection.length || selection.some(s => !sameScope(s, selection[0]))) return;
  const pins = selection.map(({ id, expected_revision }) => ({ id, expected_revision }));
  const retained = action === "cancel" ? undefined : pins.find(s => s.id === retain);
  if (action !== "cancel" && !retained) return;
  const items = pins.filter(s => s !== retained);
  if (!items.length || items.length > 32) return;
  return (): WorkDisposition => ({
    namespace: selection[0].namespace, key: createConsoleId("group"), action, items,
    ...(retained ? { retained } : {}), reason: why,
  });
}


export type GroupReceipt = Omit<WorkDisposition, "items"> & {
  actor: { kind: "principal"; id: string };
  realm_id: string;
  items: Array<Pin & { revision: number }>;
  at: string;
};
const nonblank = (value: unknown) => typeof value === "string" && !!value.trim();
const validPin = (pin?: Pin) => !!pin && nonblank(pin.id) && Number.isSafeInteger(pin.expected_revision) && pin.expected_revision > 0;

function readReceipt(value: unknown, realm: string, namespace: string, principal: string): GroupReceipt | undefined {
  const r = value as GroupReceipt | null;
  if (!r || !nonblank(realm) || !nonblank(namespace) || !nonblank(principal)
    || r.realm_id !== realm || r.namespace !== namespace || r.actor?.kind !== "principal" || r.actor.id !== principal
    || !nonblank(r.key) || !nonblank(r.reason) || typeof r.at !== "string" || !Number.isFinite(Date.parse(r.at))
    || !["cancel", "supersede", "consolidate"].includes(r.action)
    || !Array.isArray(r.items) || !r.items.length || r.items.length > 32
    || (r.action === "cancel" ? r.retained !== undefined : !validPin(r.retained))) return;
  const ids = new Set(r.retained ? [r.retained.id] : []);
  for (const item of r.items) {
    if (!validPin(item) || ids.has(item.id) || !Number.isSafeInteger(item.revision)
      || item.revision !== item.expected_revision + (r.action === "consolidate" ? 0 : 1)) return;
    ids.add(item.id);
  }
  return r;
}

// A successful transport or an unrelated receipt cannot confirm a group.
// The first commit's receipt binds this operator and the ordered revision pins.
export function dispositionConfirmed(answer: unknown, request: WorkDisposition, realm: string, principal: string) {
  const reply = readReceipt(answer, realm, request.namespace, principal);
  return !!reply && reply.key === request.key && reply.action === request.action && reply.reason === request.reason
    && reply.retained?.id === request.retained?.id && reply.retained?.expected_revision === request.retained?.expected_revision
    && reply.items.length === request.items.length && request.items.every((pin, i) =>
      reply.items[i].id === pin.id && reply.items[i].expected_revision === pin.expected_revision);
}

// The server checks all members of the group, including those on other
// pages. Locally reject withheld rows and any receipt carried on an unrelated
// item. An ordinary Related edge never establishes a consolidation.
export function groupHistory(rows: QueueRow[], principal: string | undefined, capturedAt: string | null,
  withheld: readonly string[] = []) {
  const seen = new Map<string, GroupReceipt>();
  const byItem = new Map<string, GroupReceipt[]>();
  const at = Date.parse(capturedAt ?? "");
  if (!principal || !Number.isFinite(at)) return { byItem, recent: [] };
  const hidden = new Set(withheld);
  for (const { item, id } of rows) {
    const op = item.operational;
    if (!item.realm_id || !item.namespace || !Array.isArray(op?.dispositions)
      || !Number.isSafeInteger(item.revision) || op.revision !== item.revision
      || op.work_ref?.item_id !== id || op.work_ref.realm_id !== item.realm_id || op.work_ref.namespace !== item.namespace) continue;
    for (const value of op.dispositions.slice(0, 8)) {
      const receipt = readReceipt(value, item.realm_id, item.namespace, principal);
      if (!receipt || Date.parse(receipt.at) > at || receipt.items.some(pin => hidden.has(pin.id))
        || (receipt.retained && hidden.has(receipt.retained.id))) continue;
      const revision = receipt.retained?.id === id ? receipt.retained.expected_revision
        : receipt.items.find(pin => pin.id === id)?.revision;
      if (revision === undefined || revision > item.revision!) continue;
      const key = JSON.stringify([item.realm_id, item.namespace, receipt.key]);
      const history = byItem.get(id) ?? [];
      if (history.some(r => r.key === receipt.key)) continue;
      history.push(receipt);
      byItem.set(id, history);
      seen.set(key, receipt);
    }
  }
  const recent = [...seen.values()].sort((a, b) => Date.parse(b.at) - Date.parse(a.at));
  return { byItem, recent };
}
